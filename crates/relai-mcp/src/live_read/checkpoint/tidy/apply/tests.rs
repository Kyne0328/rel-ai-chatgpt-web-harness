use super::*;
use crate::live_read::checkpoint::tidy::Publication;
use relai_read_action::ConfiguredReadRoot;
use std::fs::{self, File};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, symlink};

struct Host {
    applying: bool,
    mode: &'static str,
    acknowledgements: usize,
    grants: usize,
}

impl EffectChannel for Host {
    fn started(&mut self) -> Result<(), &'static str> {
        unreachable!()
    }

    fn tidy_probe(&mut self, probe: Value) -> ActionResult {
        assert_eq!(probe["workId"], "bound");
        assert_eq!(probe["workspace"], "p");
        match probe["step"].as_str().unwrap() {
            "inventory" => Ok(json!({"hasTaskIntegrity":true,
              "owned":["first","sub/second"],"untracked":["ambient","first","sub/second"],
              "conflicting":if self.applying && self.mode=="conflict" {vec!["first"]}else{vec![]}})),
            "labels" => {
                let count = probe["indices"].as_array().unwrap().len();
                Ok(json!({"allowed":vec![!(self.applying && self.mode=="policy"); count]}))
            }
            "journal" => {
                assert!(!self.applying);
                Ok(json!({"planId":probe["planId"],"candidateCount":probe["candidateCount"]}))
            }
            "grant" => {
                self.grants += 1;
                assert!(self.applying);
                assert_eq!(self.grants, 1);
                if self.mode == "no_grant" {
                    return Err(FAIL);
                }
                Ok(json!({"planId":probe["planId"],"appliedCount":probe["appliedCount"]}))
            }
            "applyJournal" => {
                self.acknowledgements += 1;
                assert_eq!(self.acknowledgements, 1);
                assert_eq!(self.grants, 1);
                if self.mode == "lost" {
                    return Err("LOST_ACK");
                }
                Ok(json!({"planId":probe["planId"],"appliedCount":probe["appliedCount"]}))
            }
            _ => panic!("unexpected step"),
        }
    }
}

#[test]
fn tidy_run_needs_bound_work_and_a_plan_not_a_path_or_permission_flag() {
    let input = json!({"action":"tidy_run","workspace":"p","work_id":"bound","planId":"tidy_12345_abcdef123456"});
    assert!(validate(input.as_object().unwrap()).is_ok());
    for (key, value) in [
        ("paths", json!(["first"])),
        ("apply", json!(true)),
        ("dryRun", json!(true)),
        ("work_id", json!(" ")),
        ("workspace", json!("..")),
        ("planId", json!("../tidy_a_abcdef123456")),
        ("action", json!("tidy_plan")),
        ("root", json!("/")),
        ("candidates", json!([])),
    ] {
        let mut bad = input.clone();
        bad[key] = value;
        assert!(validate(bad.as_object().unwrap()).is_err());
    }
}

#[test]
fn tidy_run_claim_preflight_rollback_and_single_use() {
    for mode in [
        "ok",
        "lost",
        "changed",
        "conflict",
        "policy",
        "wrong_work",
        "busy",
        "no_grant",
        "rollback",
        "symlink",
        "hardlink",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project");
        let state = temp.path().join("profile");
        for path in [&root, &state, &root.join("sub")] {
            fs::DirBuilder::new().mode(0o700).create(path).unwrap();
        }
        let first = root.join("first");
        let second = root.join("sub/second");
        let other = root.join("ambient");
        for path in [&first, &second, &other] {
            fs::write(path, b"owned fixture").unwrap();
        }
        let original = fs::metadata(&first).unwrap().ino();
        let profile = File::open(&state).unwrap();
        let held = ConfiguredReadRoot::admit(&json!({"path":root}), &root, &profile).unwrap();
        let owner = Owner {
            profile: &profile,
            held: &held,
            private_paths: &[],
            alias: "p",
            root: root.to_str().unwrap(),
            work_id: "bound",
        };
        let mut host = Host {
            applying: false,
            mode,
            acknowledgements: 0,
            grants: 0,
        };
        let reply = owner
            .run(&mut host, 100, || Ok(()), &mut Publication::default())
            .unwrap();
        assert_eq!(reply["candidateCount"], 2);
        let id = reply["planId"].as_str().unwrap();
        let plan = state.join("workspace-tidy/p").join(format!("{id}.json"));
        let saved = fs::read(&plan).unwrap();
        let claim = File::open(&plan).unwrap();
        host.applying = true;
        match mode {
            "changed" => fs::write(&second, b"different").unwrap(),
            "busy" => {
                // SAFETY: this test holds its own newly created plan file.
                assert_eq!(
                    unsafe { libc::flock(claim.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
                    0
                );
            }
            "symlink" => {
                fs::rename(&second, root.join("moved")).unwrap();
                symlink(&other, &second).unwrap();
            }
            "hardlink" => fs::hard_link(&second, root.join("another")).unwrap(),
            _ => {}
        }
        let active = Owner {
            work_id: if mode == "wrong_work" {
                "peer"
            } else {
                "bound"
            },
            ..owner
        };
        let result = active.apply(&mut host, id, || {
            if mode == "rollback" && !first.exists() && second.exists() {
                Err("TASK_NOT_ACTIVE")
            } else {
                Ok(())
            }
        });
        assert_eq!(fs::read(&other).unwrap(), b"owned fixture");
        if matches!(mode, "ok" | "lost") {
            assert_eq!(host.acknowledgements, 1);
            if mode == "lost" {
                assert_eq!(result.unwrap_err(), UNKNOWN);
            } else {
                let body = result.unwrap();
                assert_eq!(body["changedFiles"], json!(["first", "sub/second"]));
                assert_eq!(body["appliedCount"], 2);
            }
            assert!(!first.exists() && !second.exists() && !plan.exists());
            assert!(active.apply(&mut host, id, || Ok(())).is_err());
            assert_eq!(host.grants, 1);
        } else {
            if matches!(mode, "changed" | "conflict" | "symlink" | "hardlink") {
                let body = result.unwrap();
                assert_eq!(body["operation"], "workspaceTidyApply:preflight");
                assert_eq!(body["changed"], false);
                assert_eq!(host.grants, 0);
            } else {
                assert!(result.is_err(), "{mode}");
            }
            assert_eq!(host.acknowledgements, 0);
            assert_eq!(fs::read(&plan).unwrap(), saved);
            assert_eq!(fs::read(&first).unwrap(), b"owned fixture");
            assert_eq!(fs::metadata(&first).unwrap().ino(), original);
            assert!(second.exists());
            if mode == "rollback" {
                assert_eq!(host.grants, 1);
            }
        }
    }
}
