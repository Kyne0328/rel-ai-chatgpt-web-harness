use super::*;
use sha2::Digest;
use std::{
    fs::{self, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
    path::Path,
};

struct Host<'a> {
    state: &'a Path,
    scenario: &'a str,
    acknowledgements: usize,
}

impl EffectChannel for Host<'_> {
    fn started(&mut self) -> Result<(), &'static str> {
        unreachable!()
    }

    fn tidy_probe(&mut self, probe: Value) -> ActionResult {
        assert_eq!(probe["workspace"], "p");
        assert_eq!(probe["workId"], "bound");
        match probe["step"].as_str().unwrap() {
            "inventory" => Ok(json!({"hasTaskIntegrity":self.scenario != "baseline",
                "untracked":["ambient","conflict","first","first","second","linked","missing","folder",".env","hard"],
                "owned":["first","second","conflict","linked","missing","folder",".env","hard"],"conflicting":["conflict"]})),
            "labels" => {
                match self.scenario {
                    "cap" => assert_eq!(probe["indices"], json!([2])),
                    _ => assert_eq!(probe["indices"], json!([2, 4, 5, 6, 7, 8, 9])),
                }
                if self.scenario == "bad_labels" {
                    return Ok(json!({"allowed":[]}));
                }
                let count = probe["indices"].as_array().unwrap().len();
                let mut allowed = vec![true; count];
                if self.scenario == "policy" {
                    allowed[0] = false;
                }
                Ok(json!({"allowed":allowed}))
            }
            "journal" => {
                self.acknowledgements += 1;
                assert_eq!(self.acknowledgements, 1);
                let plan_id = probe["planId"].as_str().unwrap();
                let path = self
                    .state
                    .join("workspace-tidy/p")
                    .join(format!("{plan_id}.json"));
                let metadata = fs::symlink_metadata(&path).unwrap();
                assert_eq!(metadata.mode() & 0o7777, 0o600);
                assert_eq!(metadata.nlink(), 1);
                let bytes = fs::read(&path).unwrap();
                assert!(bytes.ends_with(b"\n"));
                let plan: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(plan["id"], plan_id);
                assert_eq!(plan["taskId"], "bound");
                assert_eq!(plan["root"], probe["root"]);
                assert_eq!(plan["mode"], "session_untracked");
                assert_eq!(plan["workspace"], "p");
                assert_eq!(
                    plan["candidates"].as_array().unwrap().len(),
                    probe["candidateCount"].as_u64().unwrap() as usize
                );
                if self.scenario == "lost" {
                    return Err("WRITER_GONE");
                }
                if self.scenario == "replaced" {
                    fs::write(path, b"{}").unwrap();
                }
                if self.scenario == "bad_ack" {
                    return Ok(json!({"planId":"other","candidateCount":0}));
                }
                Ok(json!({"planId":plan_id,"candidateCount":probe["candidateCount"]}))
            }
            _ => panic!("unexpected capability"),
        }
    }
}

#[test]
fn tidy_plan_requires_an_active_work_and_rejects_private_or_apply_inputs() {
    let mut request = json!({"action":"tidy_plan","workspace":"p"});
    assert!(super::super::select(request.as_object().unwrap()).is_err());
    request["work_id"] = json!("bound");
    let args = request.as_object().unwrap();
    assert_eq!(limit(args).unwrap(), 50);
    for (key, value) in [
        ("action", json!("tidy_run")),
        ("root", json!("/")),
        ("planId", json!("tidy_x_abcdef123456")),
        ("taskProgress", json!({})),
        ("mode", json!("all")),
        ("maxCandidates", json!(101)),
        ("maxCandidates", json!(0)),
        ("scope", json!("workspace")),
        ("candidates", json!([])),
        ("work_id", json!(" ")),
        ("workspace", json!("..")),
    ] {
        let mut a = args.clone();
        a.insert(key.into(), value);
        assert!(super::super::select(&a).is_err(), "{key}");
    }
}

#[test]
fn tidy_plan_matches_node_stat_date_at_exact_boundaries() {
    // Non-bigint Node 26 fs.statSync().mtime.toISOString() results. The
    // consecutive current-era nanoseconds straddle a binary64 rounding tie.
    for (seconds, nanos, expected) in [
        (-1, 998_499_999, "1969-12-31T23:59:59.998Z"),
        (-1, 998_500_000, "1969-12-31T23:59:59.999Z"),
        (-1, 999_499_999, "1969-12-31T23:59:59.999Z"),
        (-1, 999_500_000, "1970-01-01T00:00:00.000Z"),
        (-1, 999_999_999, "1970-01-01T00:00:00.000Z"),
        (0, 0, "1970-01-01T00:00:00.000Z"),
        (0, 499_999, "1970-01-01T00:00:00.000Z"),
        (0, 500_000, "1970-01-01T00:00:00.001Z"),
        (0, 999_500_000, "1970-01-01T00:00:01.000Z"),
        (1_797_144_895, 372_499_877, "2026-12-13T06:54:55.372Z"),
        (1_797_144_895, 372_499_878, "2026-12-13T06:54:55.373Z"),
        (1_797_144_895, 372_500_000, "2026-12-13T06:54:55.373Z"),
        (1_797_144_895, 999_500_000, "2026-12-13T06:54:56.000Z"),
    ] {
        assert_eq!(modified_at(seconds, nanos), Ok(expected.to_owned()));
    }
}

#[test]
fn tidy_plan_issues_one_atomic_owned_record_or_fails_closed_without_replay() {
    for scenario in [
        "ok",
        "baseline",
        "cap",
        "policy",
        "bad_labels",
        "lost",
        "bad_ack",
        "replaced",
        "stale",
    ] {
        let project = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        fs::set_permissions(state.path(), Permissions::from_mode(0o700)).unwrap();
        let profile = File::open(state.path()).unwrap();
        let primary = project.path().canonicalize().unwrap();
        let dir = primary.to_str().unwrap();
        let held = ConfiguredReadRoot::admit(&json!({"path":dir}), &primary, &profile).unwrap();
        for name in ["ambient", "conflict", "first", "second", ".env", "hard"] {
            fs::write(primary.join(name), name.as_bytes()).unwrap();
        }
        // Exercise the actual descriptor path, not just date formatting.
        File::open(primary.join("first"))
            .unwrap()
            .set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::new(1_797_144_895, 372_500_000),
            )
            .unwrap();
        fs::hard_link(primary.join("hard"), primary.join("other-hard")).unwrap();
        fs::create_dir(primary.join("folder")).unwrap();
        symlink("first", primary.join("linked")).unwrap();
        let mut host = Host {
            state: state.path(),
            scenario,
            acknowledgements: 0,
        };
        let mut publication = Publication::default();
        let owner = Owner {
            profile: &profile,
            held: &held,
            private_paths: &[],
            alias: "p",
            root: dir,
            work_id: "bound",
        };
        let limit = if scenario == "cap" {
            limit(
                json!({"action":"tidy_plan","workspace":"p","work_id":"bound","maxCandidates":1.9})
                    .as_object()
                    .unwrap(),
            )
            .unwrap()
        } else {
            100
        };
        let mut verify = || {
            if scenario == "stale" && state.path().join("workspace-tidy/p").exists() {
                return Err("TASK_HISTORY_UNAVAILABLE");
            }
            Ok(())
        };
        let value = owner.run(&mut host, limit, &mut verify, &mut publication);
        let receipt = publication.outcome(value);
        let bucket = state.path().join("workspace-tidy/p");
        let count = if bucket.exists() {
            fs::read_dir(&bucket).unwrap().count()
        } else {
            0
        };
        for name in ["ambient", "conflict", "first", "second", ".env", "hard"] {
            assert_eq!(fs::read(primary.join(name)).unwrap(), name.as_bytes());
        }
        if ["baseline", "bad_labels", "stale"].contains(&scenario) {
            assert_eq!((count, host.acknowledgements), (0, 0));
            let body = receipt.unwrap();
            assert_eq!(body["ok"], false);
            if scenario == "baseline" {
                assert_eq!(body["reason"], "no_session_baseline");
            } else {
                assert_eq!(body["errorCode"], "TIDY_PLAN_NOT_PUBLISHED");
            }
            continue;
        }
        assert_eq!((count, host.acknowledgements), (1, 1));
        if ["lost", "bad_ack", "replaced"].contains(&scenario) {
            assert_eq!(receipt.unwrap_err(), "TIDY_PLAN_OUTCOME_UNKNOWN");
            continue;
        }
        let body = receipt.unwrap();
        assert_eq!(body["ttlSeconds"], 900);
        let first = if scenario == "policy" {
            "second"
        } else {
            "first"
        };
        assert_eq!(body["candidates"][0]["path"], first);
        assert_eq!(
            body["candidates"][0]["sha256"],
            format!("{:x}", sha2::Sha256::digest(first.as_bytes()))
        );
        assert_eq!(body["candidateCount"], if scenario == "ok" { 2 } else { 1 });
        assert_eq!(
            body["skippedCount"],
            match scenario {
                "ok" => 5,
                "policy" => 6,
                _ => 0,
            }
        );
        for key in ["root", "taskId", "owned", "conflicting", "indices"] {
            assert!(body.get(key).is_none());
        }
        let plan_id = body["planId"].as_str().unwrap();
        if first == "first" {
            let saved: Value =
                serde_json::from_slice(&fs::read(bucket.join(format!("{plan_id}.json"))).unwrap())
                    .unwrap();
            assert_eq!(
                body["candidates"][0]["modifiedAt"],
                "2026-12-13T06:54:55.373Z"
            );
            assert_eq!(saved["candidates"], body["candidates"]);
        }
        let created = u64::from_str_radix(plan_id.split('_').nth(1).unwrap(), 36).unwrap();
        assert_eq!(
            body["expiresAt"],
            relai_config_domain::iso_from_epoch_millis(created + 900_000).unwrap()
        );
    }
}
