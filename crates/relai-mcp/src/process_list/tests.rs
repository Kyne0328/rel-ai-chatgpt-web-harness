use super::*;
use sha2::{Digest, Sha256};
use std::io::Cursor;

const PRINCIPAL: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
const REQUEST: &str = "3a619d13-b329-445e-874b-2562caffb551";
fn parsed(mut args: Value, connector: bool) -> Result<List, &'static str> {
    args["action"] = json!("list");
    List::parse(
        args.as_object().unwrap(),
        PRINCIPAL,
        BTreeSet::from(["team".to_owned(), "other".to_owned()]),
        connector,
    )
}
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}
fn roster(rows: Vec<Fact>) -> Roster {
    let t = now();
    Roster {
        header: Header {
            version: VERSION,
            request_id: REQUEST.into(),
            principal: PRINCIPAL.into(),
            work_id: String::new(),
            work_workspace: String::new(),
            count: rows.len() as u32,
            revision: 7,
            observed_ms: t,
            expires_ms: t + 3000,
        },
        rows,
    }
}
fn fact(i: usize) -> Value {
    json!({
        "principalKey":PRINCIPAL,"workspaceId":"team","workspacePath":"/unused/team",
        "processId":format!("proc_{i:024}"),"workSessionId":"prior","status":"orphaned","pid":null,
        "startedAt":"2026-12-11T00:02:00.005Z","startedMs":1796947320005_i64,"endedAt":"",
        "exitCode":null,"signal":"unobserved_restart","error":"","label":"restored café","kind":"service",
        "purpose":"fixture","commandSummary":"redacted display","cwd":".","lifecycle":"task",
        "metadataRevision":"observed","terminationConfirmed":null,"rootExitConfirmed":true,
        "terminationError":"","windowsControllerUnavailable":false,"windowsRecovery":"","recoveryArchivedAt":"",
        "executionRunning":false,"stdoutBytes":3,"stderrBytes":0,"stdoutDroppedBytes":0,"stderrDroppedBytes":0,
        "stdoutStartOffset":0,"stderrStartOffset":0,"environmentKeys":["LANG"],"pty":false,"columns":80,"rows":24
    })
}
fn row(i: usize) -> Fact {
    serde_json::from_value(fact(i)).unwrap()
}
fn lines(n: u32) -> Vec<Value> {
    let t = now();
    let mut frames = vec![
        json!({"version":VERSION,"requestId":REQUEST,"principal":PRINCIPAL,"workId":"",
        "workWorkspace":"","count":n,"revision":12,"observedMs":t,"expiresMs":t+3000}),
    ];
    frames.extend((0..n).map(|i| fact(i as usize)));
    frames.push(json!({"version":VERSION,"requestId":REQUEST,"count":n,"principal":PRINCIPAL,"revision":12,"observedMs":t}));
    frames
}
fn read(rows: &[Value]) -> Result<Roster, &'static str> {
    let data = rows.iter().map(|r| format!("{r}\n")).collect::<String>();
    read_roster(&mut Cursor::new(data), REQUEST, false, true)
}

#[test]
fn observed_empty_is_distinct_from_stale_foreign_or_incomplete() {
    assert_eq!(read(&lines(0)).unwrap().rows.len(), 0);
    assert_eq!(read(&lines(2)).unwrap().rows.len(), 2);
    let mut f = lines(2);
    assert!(read(&f[..3]).is_err());
    f.push(json!({}));
    assert!(read(&f).is_err());
    let mut f = lines(2);
    f[2] = f[1].clone();
    assert!(read(&f).is_err());
    for (key, invalid) in [
        ("requestId", json!("different")),
        ("principal", json!("other")),
        ("count", json!(2)),
        ("revision", json!(13)),
        ("observedMs", json!(1)),
    ] {
        let mut f = lines(1);
        f[2][key] = invalid;
        assert!(read(&f).is_err(), "footer {key}");
    }
    let mut f = lines(1);
    f[0]["expiresMs"] = json!(0);
    assert!(read(&f).is_err());
    let mut f = lines(1);
    f[0]["observedMs"] = json!(1);
    assert!(read(&f).is_err());
    let mut f = lines(1);
    f[1]["command"] = json!("not an observation");
    assert!(read(&f).is_err());
    let mut f = lines(1);
    f[1]["stdoutPath"] = json!("/no");
    assert!(read(&f).is_err());
}

#[test]
fn authorized_scope_precedes_status_order_and_cap_and_never_reads_another_owners_rows() {
    let mut foreign = row(1);
    foreign.principal_key = "different".into();
    let mut unowned = row(2);
    unowned.principal_key.clear();
    let mut outside = row(3);
    outside.workspace_id = "other".into();
    let mut stopped = row(4);
    stopped.status = "stopped".into();
    let mut newest = row(7);
    newest.started_ms = Some(newest.started_ms.unwrap() + 1);
    let body = parsed(json!({"workspace":"team","limit":2.9}), true)
        .unwrap()
        .call(roster(vec![
            foreign,
            unowned,
            outside,
            stopped,
            row(5),
            row(6),
            newest,
        ]))
        .unwrap();
    assert_eq!(body["count"], 2);
    for (index, id) in [7, 5].into_iter().enumerate() {
        let item = &body["processes"][index];
        assert_eq!(item["processId"], fact(id)["processId"]);
        assert_eq!(item["ok"], false);
        assert_eq!(item["stdoutBytes"], 3);
        for name in [
            "principalKey",
            "workspacePath",
            "commandSummary",
            "environmentKeys",
            "workspaceId",
            "pid",
            "stderrBytes",
        ] {
            assert!(item.get(name).is_none(), "{name}");
        }
        assert_eq!(item.get("exitCode"), Some(&Value::Null));
        assert_eq!(item.get("terminationConfirmed"), Some(&Value::Null));
    }
}

#[test]
fn direct_stdio_and_work_inference_preserve_terminal_and_session_rules() {
    let mut record = row(4);
    record.status = "stopped".into();
    record.principal_key.clear();
    let full = parsed(json!({"status":"stopped"}), false)
        .unwrap()
        .call(roster(vec![record, row(2)]))
        .unwrap();
    assert_eq!(full["count"], 1);
    let entry = &full["processes"][0];
    assert_eq!(entry["environmentKeys"], json!(["LANG"]));
    assert_eq!(entry["workSessionId"], "prior");
    assert_eq!(entry["commandSummary"], "redacted display");
    for (args, expected) in [
        (json!({"activeOnly":false}), 0),
        (json!({"includeTerminal":true}), 1),
        (json!({"status":"stopped"}), 1),
    ] {
        let mut data = roster(vec![row(1)]);
        data.rows[0].status = "stopped".into();
        data.header.work_id = "active-or-terminal".into();
        data.header.work_workspace = "team".into();
        let mut args = args;
        args["work_id"] = json!("active-or-terminal");
        let body = parsed(args, true).unwrap().call(data).unwrap();
        assert_eq!(body["count"], expected);
    }
    let mut wrong = roster(vec![row(2)]);
    wrong.header.work_id = "id".into();
    wrong.header.work_workspace = "other".into();
    assert_eq!(
        parsed(json!({"workspace":"team","work_id":"id"}), true)
            .unwrap()
            .call(wrong),
        Err("PROCESS_WORKSPACE_MISMATCH")
    );
    let mut foreign = roster(vec![row(3)]);
    foreign.header.principal = "other".into();
    assert_eq!(
        parsed(json!({}), false).unwrap().call(foreign),
        Err("AUTHORIZATION_DENIED")
    );
}
#[test]
fn rejects_forged_observations_and_unknown_arguments() {
    assert!(parsed(json!({}), true).is_err());
    for args in [
        json!({"workspace":"not-configured"}),
        json!({"status":"other"}),
        json!({"work_id":"id","independent":true}),
        json!({"limit":0}),
        json!({"limit":501}),
        json!({"cursor":"x"}),
        json!({"includeTail":true}),
        json!({"processRoster":[]}),
        json!({"principal":PRINCIPAL}),
        json!({"terminalOnly":true}),
        json!({"rows":[]}),
    ] {
        assert!(parsed(args, false).is_err());
    }
}

#[test]
fn complete_observation_wins_after_legacy_helper_and_page_bounds() {
    let mut rows = (0..5010).map(row).collect::<Vec<_>>();
    rows[5009].started_ms = Some(1796947320006);
    let body = parsed(json!({"workspace":"team","limit":2}), false)
        .unwrap()
        .call(roster(rows))
        .unwrap();
    assert_eq!(body["processes"][0]["processId"], fact(5009)["processId"]);
    assert_eq!(body["processes"][1]["processId"], fact(0)["processId"]);
}

#[test]
fn non_transitive_timestamp_order_matches_the_pinned_runtime() {
    // Differential vectors from Node 26.8.2: Uint32 positions sorted by
    // (keys[b] - keys[a]), with an unknown timestamp represented as NaN.
    for (n, digest) in [
        (
            4,
            "9e97865f268fbcc4190687a97d459d7ac09dfaded381b251528e2041ffe51739",
        ),
        (
            63,
            "7e2ed9b30d5aaadb175b2c65417e47365b7947788c9cd6a80206f4ae784570b1",
        ),
        (
            64,
            "6da4f0793f22dcfe9727265f350ece6f50922769755a177a4ac574f4ae400e5e",
        ),
        (
            129,
            "8a17765ab04a0f6527ac1d1cfb4bb046a2ad412a0d0575c53135c49fb20924cd",
        ),
        (
            373,
            "b27f80d812d13fa04cfed967419926ba38266c1d8d292f3cd06a3b0ab305e0c8",
        ),
        (
            1100,
            "e2e9823c8f29e91e8a6df5152a3d3a99919f1f3b7b43cb4eac004fd01aaeab80",
        ),
        (
            5010,
            "743aa211532b6194d5c186ce81e5f71237711b6e77bc0e6b4b25785d1719797c",
        ),
    ] {
        let keys = (0_i64..n)
            .map(|i| (i % 29 != 1 && i % 139 != 110).then_some((i * 73 + i * i * 47 + 31) % 3859))
            .collect::<Vec<_>>();
        let order = historical_order::ordered(&keys);
        let bytes = order
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(format!("{:x}", Sha256::digest(bytes)), digest, "range {n}");
    }
}

#[test]
fn only_running_list_can_consume_one_private_observation_and_emit_a_trace() {
    use crate::installed_action_protocol::{InstalledTransport, serve_installed_action};
    for admitted in [false, true] {
        let mut frames = vec![
            json!({"version":VERSION,"requestId":REQUEST,"principalFingerprint":PRINCIPAL,
                "traceDispatch":true,"request":{"method":"tools/call","tool":"relai_process",
                    "arguments":{"action":"list","workspace":"team"}}}),
            json!({"version":VERSION,"requestId":REQUEST,"runAdmitted":admitted}),
        ];
        frames.extend(lines(1));
        let data = frames
            .into_iter()
            .map(|r| format!("{r}\n"))
            .collect::<String>();
        let mut out = vec![];
        serve_installed_action(
            &mut Cursor::new(data),
            &mut out,
            InstalledTransport::AuthenticatedHttp,
            |_, _, _| {
                InstalledAction::Ready(InstalledPreparedAction {
                    scope: InstalledPreparedScope {
                        workspace_alias: "team".into(),
                        work_phase: WorkPhase::Host,
                        work_id: None,
                        clear_revision: None,
                    },
                    execute: Box::new(|_, channel| {
                        assert!(channel.process_roster().is_err());
                        channel.started()?;
                        let roster = channel.process_roster()?;
                        assert!(channel.process_roster().is_err());
                        parsed(json!({"workspace":"team"}), true)?.call(roster)
                    }),
                })
            },
        )
        .unwrap();
        let replies = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str::<Value>(s).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(replies[0]["ready"]["workPhase"], "host");
        if admitted {
            assert_eq!(replies.len(), 4);
            assert_eq!(replies[1]["running"], true);
            assert_eq!(
                replies[2]["dispatchReceipt"],
                json!({"method":"tools/call","routedBinding":"relai_process:list","transport":"streamable-http"})
            );
            assert_eq!(replies[3]["value"]["count"], 1);
        } else {
            assert_eq!(replies.len(), 2);
            assert_eq!(replies[1]["ok"], false);
        }
    }
}

fn prepared_read(
    mut args: Value,
    connector: bool,
) -> Result<super::read::ProcessRead, &'static str> {
    args["action"] = json!("read");
    if args.get("processId").is_none() {
        args["processId"] = fact(1)["processId"].clone();
    }
    super::read::ProcessRead::parse(
        args.as_object().unwrap(),
        PRINCIPAL,
        BTreeSet::from(["team".to_owned(), "other".to_owned()]),
        connector,
    )
}

fn retained_logs(stdout: &[u8], stderr: &[u8]) -> (tempfile::TempDir, std::fs::File, Fact) {
    use std::{fs, os::unix::fs::DirBuilderExt};
    let mut row = row(1);
    row.status = "stopped".into();
    row.stdout_start_offset = 47;
    row.stdout_bytes = 47 + stdout.len() as u64;
    row.stderr_start_offset = 19;
    row.stderr_bytes = 19 + stderr.len() as u64;
    let tmp = tempfile::tempdir().unwrap();
    let slot = tmp.path().join("processes").join(&row.process_id);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&slot)
        .unwrap();
    for (name, data) in [("stdout.log", stdout), ("stderr.log", stderr)] {
        use std::os::unix::fs::PermissionsExt;
        let path = slot.join(name);
        fs::write(&path, data).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    let state = fs::File::open(tmp.path()).unwrap();
    (tmp, state, row)
}

#[test]
fn process_read_single_manager_observation_is_complete_and_action_scoped() {
    for count in [0, 1, 2] {
        let data = lines(count)
            .iter()
            .map(|r| format!("{r}\n"))
            .collect::<String>();
        assert_eq!(
            read_roster(&mut Cursor::new(data), REQUEST, true, true).is_ok(),
            count == 1
        );
    }
    let (_tmp, state, _) = retained_logs(b"abc", b"");
    let read = prepared_read(json!({"workspace":"team"}), true).unwrap();
    for rows in [vec![], vec![row(2)], vec![row(1), row(2)]] {
        assert!(read.call(&state, roster(rows)).is_err());
    }
    let mut stale = roster(vec![row(1)]);
    stale.header.expires_ms = 0;
    assert!(read.call(&state, stale).is_err());
    let mut foreign = row(1);
    foreign.principal_key = "other".into();
    assert_eq!(
        read.call(&state, roster(vec![foreign])).unwrap_err(),
        "PROCESS_ACCESS_DENIED"
    );
    let mut outside = row(1);
    outside.workspace_id = "other".into();
    assert_eq!(
        read.call(&state, roster(vec![outside])).unwrap_err(),
        "PROCESS_WORKSPACE_MISMATCH"
    );
    for extra in [
        json!({"workspace":"team","stdoutPath":"forged"}),
        json!({"workspace":"team","processRoster":[]}),
        json!({"workspace":"team","maxBytes":999}),
        json!({"workspace":"team","stderrOffset":-1}),
        json!({"workspace":"team","maxBytes":1048577}),
        json!({"workspace":"team","metadataRevision":false}),
        json!({"workspace":"team","includeMetadata":"false"}),
        json!({"work_id":"w","independent":true}),
        json!({}),
    ] {
        assert!(prepared_read(extra, true).is_err());
    }
}

#[test]
fn process_read_uses_work_scope_not_creator_and_pages_each_stream_independently() {
    let mut stdout = vec![b'a'; 999];
    stdout.extend_from_slice("é!".as_bytes());
    let (_tmp, state, record) = retained_logs(&stdout, b"\xef\xbb\xbfok");
    let read = prepared_read(json!({"work_id":"current","maxBytes":1000}), true).unwrap();
    let mut observed = roster(vec![record]);
    observed.header.work_id = "current".into();
    observed.header.work_workspace = "team".into();
    let reply = read.call(&state, observed).unwrap();
    assert_eq!(reply["workSessionId"], "prior");
    assert_eq!(reply["ok"], true);
    assert_eq!(reply["workspace"], "team");
    assert_eq!(reply["metadataRevision"], "observed");
    for key in [
        "commandSummary",
        "workspacePath",
        "principalKey",
        "environmentKeys",
        "stdoutPath",
        "revision",
    ] {
        assert!(reply.get(key).is_none());
    }
    let out = &reply["stdout"];
    assert_eq!(out["truncatedBefore"], true);
    assert_eq!(out["truncated"], true);
    assert_eq!(
        out["offset"]
            .as_u64()
            .or_else(|| out["offset"].as_f64().map(|v| v as u64)),
        Some(47)
    );
    assert_eq!(out["nextOffset"].as_f64(), Some(1047.0));
    assert_eq!(out["invalidUtf8"], true);
    use base64::{Engine, engine::general_purpose::STANDARD};
    assert_eq!(
        STANDARD.decode(out["base64"].as_str().unwrap()).unwrap(),
        stdout[..1000]
    );
    assert_eq!(reply["stderr"]["text"], "ok");
    assert_eq!(reply["stderr"]["nextOffset"].as_f64(), Some(24.0));
    assert_eq!(reply["stderr"]["truncated"], false);
    assert!(reply["stderr"].get("invalidUtf8").is_none());
}

#[test]
fn process_read_preserves_revision_delta_eof_and_missing_stream_recovery() {
    use std::fs;
    for (metadata, revision, show) in [
        (true, "observed", false),
        (true, "new", true),
        (false, "new", false),
    ] {
        let (tmp, state, record) = retained_logs(b"abc", b"def");
        fs::remove_file(
            tmp.path()
                .join("processes")
                .join(&record.process_id)
                .join("stderr.log"),
        )
        .unwrap();
        let action = prepared_read(
            json!({"workspace":"team","stdoutOffset":99999,
            "stderrOffset":21,"includeMetadata":metadata,"metadataRevision":revision}),
            false,
        )
        .unwrap();
        let reply = action.call(&state, roster(vec![record])).unwrap();
        assert_eq!(reply.get("workspace").is_some(), show);
        assert_eq!(reply["metadataRevision"], "observed");
        assert_eq!(reply["stdout"]["nextOffset"].as_f64(), Some(50.0));
        assert_eq!(reply["stdout"]["truncated"], false);
        assert_eq!(reply["stderr"]["offset"].as_f64(), Some(19.0));
        assert_eq!(reply["stderr"]["truncated"], true);
        assert_eq!(reply["stderr"]["text"], "");
    }
    let (_tmp, state, record) = retained_logs(b"abc", b"def");
    let action = prepared_read(
        json!({"workspace":"team","stdoutOffset":47.5,"stderrOffset":20}),
        false,
    )
    .unwrap();
    let reply = action.call(&state, roster(vec![record])).unwrap();
    assert_eq!(reply["stdout"]["text"], "");
    assert_eq!(reply["stdout"]["nextOffset"].as_f64(), Some(47.0));
    assert_eq!(reply["stderr"]["text"], "ef");
}

#[test]
fn process_read_does_not_disclose_either_stream_after_linked_file_or_parent() {
    use std::{fs, os::unix::fs::symlink};
    let read = prepared_read(json!({"workspace":"team"}), true).unwrap();
    for case in ["symlink", "hardlink", "parent"] {
        let (tmp, state, record) = retained_logs(b"ok", b"not disclosed");
        let parent = tmp.path().join("processes").join(&record.process_id);
        let path = parent.join("stderr.log");
        let outside = tmp.path().join("target");
        if case == "parent" {
            fs::rename(&parent, &outside).unwrap();
            symlink(&outside, &parent).unwrap();
        } else if case == "symlink" {
            fs::rename(&path, &outside).unwrap();
            symlink(&outside, &path).unwrap();
        } else {
            fs::hard_link(&path, &outside).unwrap();
        }
        assert_eq!(
            read.call(&state, roster(vec![record])).unwrap_err(),
            "PROCESS_READ_UNAVAILABLE"
        );
    }
}

#[test]
fn process_write_go_scope_one_delivery_and_no_replay_on_broken_ack() {
    use crate::installed_action_protocol::{
        InstalledRequest, InstalledTransport, serve_installed_action,
    };
    let id = format!("proc_{:024}", 0);
    let exchange = |mut args: Value,
                    work: &str,
                    pty: bool,
                    go: bool,
                    ack: &str,
                    row_update: Value| {
        args["action"] = json!("write");
        args["processId"] = json!(id);
        args["workspace"] = json!("team");
        if !work.is_empty() {
            args["work_id"] = json!(work);
        }
        let mut frames = vec![
            json!({"version":VERSION,"requestId":REQUEST,"principalFingerprint":PRINCIPAL,"traceDispatch":true,
                "request":{"method":"tools/call","tool":"relai_process","arguments":args}}),
            json!({"version":VERSION,"requestId":REQUEST,"runAdmitted":go}),
        ];
        let mut observation = lines(1);
        observation[0]["workId"] = json!(work);
        if !work.is_empty() {
            observation[0]["workWorkspace"] = json!("team");
        }
        observation[1]["status"] = json!("running");
        observation[1]["pty"] = json!(pty);
        observation[1]
            .as_object_mut()
            .unwrap()
            .extend(row_update.as_object().unwrap().clone());
        frames.extend(observation);
        if ack != "lost" {
            let receipt = json!({"version":VERSION,"requestId":if ack=="foreign" {"other"} else {REQUEST},
                "processWriteStatus":"running"});
            frames.push(receipt.clone());
            if ack == "duplicate" {
                frames.push(receipt);
            }
        }
        let data = frames.iter().map(|r| format!("{r}\n")).collect::<String>();
        let mut output = Vec::new();
        serve_installed_action(
            &mut Cursor::new(data),
            &mut output,
            InstalledTransport::AuthenticatedHttp,
            |transport, principal, request| {
                let InstalledRequest::Call { arguments, .. } = request else {
                    panic!()
                };
                let action = match super::write::ProcessWrite::parse(
                    &arguments,
                    principal,
                    BTreeSet::from(["team".to_owned()]),
                    transport.connector(),
                ) {
                    Ok(action) => action,
                    Err(code) => return InstalledAction::Complete(Err(code)),
                };
                InstalledAction::Ready(InstalledPreparedAction {
                    scope: InstalledPreparedScope {
                        workspace_alias: "team".into(),
                        work_id: (!work.is_empty()).then(|| work.to_owned()),
                        work_phase: WorkPhase::Host,
                        clear_revision: None,
                    },
                    execute: Box::new(move |_, channel| {
                        assert!(channel.process_write(json!({})).is_err());
                        channel.started()?;
                        let result = action.call(channel.process_roster()?, channel);
                        if result.is_ok() {
                            assert!(channel.process_write(json!({})).is_err());
                        }
                        result
                    }),
                })
            },
        )
        .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    for (input, resize, bytes) in [
        (Some(0), false, 0),
        (Some(1048576), false, 1048576),
        (None, true, 0),
        (Some(4), true, 4),
    ] {
        let mut args = json!({});
        if let Some(len) = input {
            args["inputBytes"] = json!(len);
        }
        if resize {
            args["columns"] = json!(119.8);
            args["rows"] = json!(36);
        }
        let got = exchange(args, "prior", resize, true, "success", json!({}));
        assert_eq!(got.len(), 5, "{got:?}");
        assert_eq!(got[0]["ready"]["workPhase"], "host");
        assert_eq!(got[1]["running"], true);
        assert_eq!(
            got[2]["processWrite"],
            json!({"processId":id,"revision":12,
            "inputBytes":input,"resize":resize.then_some([119,36])})
        );
        assert_eq!(
            got[3]["dispatchReceipt"],
            json!({"transport":"streamable-http",
            "method":"tools/call","routedBinding":"relai_process:write"})
        );
        let mut body = json!({"ok":true,"processId":id,"acceptedBytes":bytes,"status":"running"});
        if resize {
            body["columns"] = json!(119);
            body["rows"] = json!(36);
            body["resized"] = json!(true);
        }
        assert_eq!(got[4]["value"], body);
    }
    let plain = json!({"inputBytes":4});
    assert_eq!(
        exchange(plain.clone(), "", false, true, "success", json!({}))[4]["value"]["acceptedBytes"],
        4
    );
    for (args, work, pty, go, update, code) in [
        (
            plain.clone(),
            "prior",
            false,
            false,
            json!({}),
            "NATIVE_ACTION_LEASE_UNAVAILABLE",
        ),
        (
            plain.clone(),
            "other",
            false,
            true,
            json!({}),
            "PROCESS_SESSION_MISMATCH",
        ),
        (
            plain.clone(),
            "prior",
            false,
            true,
            json!({"principalKey":"foreign"}),
            "PROCESS_ACCESS_DENIED",
        ),
        (
            plain.clone(),
            "prior",
            false,
            true,
            json!({"workspaceId":"other"}),
            "PROCESS_WORKSPACE_MISMATCH",
        ),
        (
            plain.clone(),
            "prior",
            false,
            true,
            json!({"status":"stopped"}),
            "PROCESS_INPUT_CLOSED",
        ),
        (
            json!({"inputBytes":1048577}),
            "prior",
            false,
            true,
            json!({}),
            "PROCESS_INPUT_TOO_LARGE",
        ),
        (
            json!({"columns":90,"rows":30}),
            "prior",
            false,
            true,
            json!({}),
            "PROCESS_RESIZE_NOT_PTY",
        ),
        (
            json!({"columns":90,"inputBytes":0}),
            "prior",
            true,
            true,
            json!({}),
            "PROCESS_RESIZE_INCOMPLETE",
        ),
        (
            json!({"columns":1001,"rows":30}),
            "prior",
            true,
            true,
            json!({}),
            "INVALID_TOOL_ARGUMENTS",
        ),
        (
            json!({"input":"private"}),
            "prior",
            true,
            true,
            json!({}),
            "INVALID_TOOL_ARGUMENTS",
        ),
    ] {
        let got = exchange(args, work, pty, go, "lost", update);
        assert_eq!(got.last().unwrap()["errorCode"], code, "{got:?}");
        assert!(
            got.iter()
                .all(|v| v.get("processWrite").is_none() && v.get("dispatchReceipt").is_none())
        );
    }
    for ack in ["lost", "foreign", "duplicate"] {
        let got = exchange(plain.clone(), "prior", false, true, ack, json!({}));
        assert_eq!(
            got.last().unwrap()["errorCode"],
            "PROCESS_WRITE_UNAVAILABLE"
        );
        assert_eq!(
            got.iter()
                .filter(|v| v.get("processWrite").is_some())
                .count(),
            1
        );
        assert!(got.iter().all(|v| v.get("dispatchReceipt").is_none()));
    }
}

// Exercise the actual private channel against disposable held log files.
// No controller, PID or operating-system effect exists in this fixture.
#[test]
fn process_stop_binds_live_identity_and_never_replays_an_uncertain_outcome() {
    use crate::installed_action_protocol::{
        InstalledRequest, InstalledTransport, serve_installed_action,
    };
    let id = format!("proc_{:024}", 1);
    let exchange = |case: &str, args: Value| {
        let mut args = args;
        args["action"] = json!("stop");
        args["processId"] = json!(id);
        // Recovery is deliberately attributed to a Work other than the creator.
        args["work_id"] = json!("recovery");
        let mut frames = vec![
            json!({"version":VERSION,"requestId":REQUEST,"principalFingerprint":PRINCIPAL,"traceDispatch":true,
                "request":{"method":"tools/call","tool":"relai_process","arguments":args}}),
            json!({"version":VERSION,"requestId":REQUEST,"runAdmitted":case!="no-go"}),
        ];
        let mut start = lines(1);
        start[0]["workId"] = json!("recovery");
        start[0]["workWorkspace"] = json!("team");
        start[1] = fact(1);
        start[1]["status"] = json!(if case == "duplicate" {
            "exited"
        } else if case == "recovery" {
            "orphaned"
        } else {
            "running"
        });
        start[1]["terminationConfirmed"] = json!(case == "duplicate");
        if case == "principal" {
            start[1]["principalKey"] = json!("foreign");
        }
        if case == "workspace" {
            start[1]["workspaceId"] = json!("foreign");
        }
        frames.extend(start.clone());
        let mut bytes = vec![b'x'; 120];
        bytes.extend(vec![b'y'; 8192]);
        let (_tmp, state, record) = retained_logs(&bytes, b"stderr");
        if case == "linked" {
            let file = _tmp.path().join("processes").join(&id).join("stderr.log");
            std::fs::hard_link(file, _tmp.path().join("outside")).unwrap();
        }
        if case != "lost" {
            frames.push(
                json!({"version":VERSION,"requestId":if case=="foreign" {"wrong"} else {REQUEST},
                "processStopRevision":if case=="wrong-revision" {11} else {12}}),
            );
            let mut after = start;
            after[1]["status"] = json!(match case {
                "duplicate" => "exited",
                "unconfirmed" => "orphaned",
                "running" => "running",
                _ => "stopped",
            });
            after[1]["terminationConfirmed"] = json!(case != "unconfirmed");
            after[1]["stdoutBytes"] = json!(record.stdout_bytes);
            after[1]["stderrBytes"] = json!(record.stderr_bytes);
            after[1]["stdoutStartOffset"] = json!(record.stdout_start_offset);
            after[1]["stderrStartOffset"] = json!(record.stderr_start_offset);
            if case == "replaced" {
                after[1]["startedAt"] = json!("replacement");
            }
            if case == "owner-change" {
                after[1]["principalKey"] = json!("foreign");
            }
            if case == "wrong-work" {
                after[0]["workId"] = json!("other");
            }
            if case == "incomplete" {
                after.pop();
            }
            frames.extend(after);
            if case == "extra" {
                frames.push(json!({}));
            }
        }
        let data = frames.iter().map(|r| format!("{r}\n")).collect::<String>();
        let mut output = Vec::new();
        serve_installed_action(
            &mut Cursor::new(data),
            &mut output,
            InstalledTransport::AuthenticatedHttp,
            |transport, principal, request| {
                let InstalledRequest::Call { arguments, .. } = request else {
                    panic!()
                };
                let stop = match super::stop::ProcessStop::parse(
                    &arguments,
                    principal,
                    BTreeSet::from(["team".to_owned()]),
                    transport.connector(),
                ) {
                    Ok(stop) => stop,
                    Err(code) => return InstalledAction::Complete(Err(code)),
                };
                InstalledAction::Ready(InstalledPreparedAction {
                    scope: InstalledPreparedScope {
                        workspace_alias: String::new(),
                        work_id: Some("recovery".into()),
                        work_phase: WorkPhase::Host,
                        clear_revision: None,
                    },
                    execute: Box::new(move |_, channel| {
                        assert!(channel.process_stop(json!({})).is_err());
                        channel.started()?;
                        let observed = channel.process_roster()?;
                        let result = stop.call(&state, observed, channel);
                        assert!(channel.process_stop(json!({})).is_err());
                        result
                    }),
                })
            },
        )
        .unwrap();
        String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .collect::<Vec<_>>()
    };
    for (case, args, grace) in [
        ("live", json!({}), 3000),
        ("duplicate", json!({"graceMs":0}), 0),
        ("recovery", json!({"graceMs":4.9}), 4),
        ("unconfirmed", json!({"graceMs":30000}), 30000),
    ] {
        let frames = exchange(case, args);
        assert_eq!(frames.len(), if case == "unconfirmed" { 4 } else { 5 });
        assert_eq!(frames[0]["ready"]["workPhase"], "host");
        assert_eq!(frames[1]["running"], true);
        assert_eq!(
            frames[2]["processStop"],
            json!({"processId":id,"revision":12,
            "operation":if case=="duplicate" {"flush"}else{"terminate"},"graceMs":grace})
        );
        if case == "unconfirmed" {
            // A valid orphaned outcome is public, not a successful receipt.
            assert!(frames.iter().all(|f| f.get("dispatchReceipt").is_none()));
        } else {
            assert_eq!(
                frames[3]["dispatchReceipt"],
                json!({"transport":"streamable-http",
                "method":"tools/call","routedBinding":"relai_process:stop"})
            );
        }
        let value = &frames.last().unwrap()["value"];
        assert_eq!(value["duplicate"], case == "duplicate");
        assert_eq!(value["ok"], case != "unconfirmed");
        assert_eq!(value["terminationConfirmed"], case != "unconfirmed");
        assert_eq!(value["stdoutTail"], "y".repeat(8192));
        assert_eq!(value["stderrTail"], "stderr");
        assert_eq!(value["workSessionId"], "prior");
        assert!(value.get("canArchiveRecovery").is_none());
        assert!(value.get("principalKey").is_none());
    }
    for (case, args) in [
        ("no-go", json!({})),
        ("principal", json!({})),
        ("workspace", json!({})),
        ("injected", json!({"pid":17})),
        ("injected", json!({"operation":"terminate"})),
        ("invalid", json!({"graceMs":30001})),
        ("invalid", json!({"graceMs":-1})),
        ("invalid", json!({"independent":true})),
    ] {
        let frames = exchange(case, args);
        assert_eq!(frames.last().unwrap()["ok"], false);
        assert!(
            frames
                .iter()
                .all(|v| v.get("processStop").is_none() && v.get("dispatchReceipt").is_none())
        );
    }
    for case in [
        "lost",
        "wrong-revision",
        "foreign",
        "wrong-work",
        "replaced",
        "owner-change",
        "running",
        "incomplete",
        "extra",
        "linked",
    ] {
        let frames = exchange(case, json!({}));
        assert_eq!(
            frames
                .iter()
                .filter(|v| v.get("processStop").is_some())
                .count(),
            1,
            "{case}"
        );
        assert_eq!(frames.last().unwrap()["ok"], false, "{case}");
        assert!(
            frames
                .iter()
                .all(|v| v.get("dispatchReceipt").is_none() && v.get("value").is_none()),
            "{case}"
        );
    }
}

fn start_request(args: Value) -> Result<start::Start, &'static str> {
    start::Start::parse(
        args.as_object().unwrap(),
        PRINCIPAL,
        BTreeSet::from(["team".into()]),
        true,
    )
}

#[test]
fn start_reuses_first_matching_active_record_and_rejects_changed_scope() {
    let args = json!({"action":"start","workspace":"team","work_id":"prior","kind":"service","purposeLength":1,"lifecycle":"task"});
    let bucket = || {
        let mut first = row(1);
        first.status = "exited".into();
        let mut active = row(2);
        active.status = "running".into();
        let mut next = row(3);
        next.status = "starting".into();
        let mut r = roster(vec![first, active, next]);
        r.header.work_id = "prior".into();
        r.header.work_workspace = "team".into();
        r
    };
    let decide = |r| start_request(args.clone()).unwrap().call(r);
    let d = decide(bucket()).unwrap();
    assert_eq!(d["operation"], "reuse");
    assert_eq!(d["processId"], row(2).process_id);
    let mut r = bucket();
    r.rows.truncate(1);
    assert_eq!(decide(r).unwrap()["operation"], "launch");
    let mut r = bucket();
    r.header.work_workspace.clear();
    assert_eq!(decide(r), Err("PROCESS_TASK_WORKSPACE_REQUIRED"));
    let mut r = bucket();
    r.rows[1].principal_key = "B".repeat(43);
    assert_eq!(decide(r), Err("PROCESS_ACCESS_DENIED"));
    let mut r = bucket();
    r.rows[1].work_session_id = "other".into();
    assert_eq!(decide(r), Err("PROCESS_START_UNAVAILABLE"));
    let mut r = bucket();
    r.header.expires_ms = 0;
    assert!(decide(r).is_err());
}

#[test]
fn start_only_accepts_metadata_and_preserves_stock_bounds() {
    let args =
        json!({"action":"start","workspace":"team","kind":"interactive","purposeLength":300});
    let d = start_request(args.clone())
        .unwrap()
        .call(roster(vec![]))
        .unwrap();
    assert_eq!(d["operation"], "launch");
    assert!(d["processId"].is_null());
    assert_eq!(d["lifecycle"], "persistent");
    assert_eq!(d["columns"], 80);
    assert_eq!(d["rows"], 24);
    assert_eq!(d["startupWaitMs"], 750);
    assert_eq!(d["maxLogBytes"], 16 * 1024 * 1024);
    let mut p = args.clone();
    p["pty"] = json!(true);
    p["columns"] = json!(123.5);
    p["rows"] = json!(1800);
    p["startupWaitMs"] = json!(0);
    p["maxLogBytes"] = json!(1000);
    p["reuseExisting"] = json!(false);
    let d = start_request(p.clone())
        .unwrap()
        .call(roster(vec![]))
        .unwrap();
    assert_eq!(d["columns"], 123);
    assert_eq!(d["rows"], 1000);
    assert_eq!(d["startupWaitMs"], 0);
    assert_eq!(d["maxLogBytes"], 65536);
    assert!(
        start_request(p)
            .unwrap()
            .call(roster(vec![row(1)]))
            .is_err()
    );
    for (key, value) in [
        ("kind", json!("other")),
        ("purposeLength", json!(301)),
        ("purposeLength", json!(0)),
        ("lifecycle", json!("task")),
        ("workspace", json!("foreign")),
        ("rows", json!(10)),
        ("input", json!("private")),
        ("command", json!("never")),
        ("processId", json!("untrusted")),
        ("owner", json!("unknown")),
        ("reuseExisting", json!(0)),
        ("env", json!({})),
    ] {
        let mut p = args.clone();
        p[key] = value;
        assert!(start_request(p).is_err(), "{key}");
    }
    let mut p = args;
    p["kind"] = json!("watcher");
    p["pty"] = json!(true);
    assert!(matches!(
        start_request(p),
        Err("PROCESS_START_PTY_REQUIRES_INTERACTIVE")
    ));
}
