use super::*;
use crate::{
    arm::Arm,
    browse_bootstrap::OwnedPeerLease,
    folder_approval::VerifiedDashboardSession,
    folder_picker_channel::{NativeChoice, PickerNative},
    native_browse_dispatch::NativeBrowse,
    native_ui_wire::{HostLink, Reply, ServiceLink},
    overview::Overview,
    picker_owner::Picker,
};
use relai_rust::normal_config::ConfigLocation;
use serde_json::{Value, json};
use std::{
    fs,
    io::pipe,
    num::NonZeroU64,
    os::{fd::AsRawFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, Instant},
};

fn n(i: u64) -> NonZeroU64 {
    NonZeroU64::new(i).unwrap()
}
fn gesture(seq: u64) -> Gesture {
    Gesture {
        sequence: n(seq),
        view: View {
            document: n(3),
            modal: n(7),
        },
    }
}
fn choice(profile: &Path, chosen: &Path, alias: &str) -> NativeCreate {
    // Real service/private channel parsers and the normal dispatcher construct
    // the non-forgeable NativeCreate and actual O_PATH directory pin.
    let (reply, host_reply) = pipe().unwrap();
    let (host_requests, requests) = pipe().unwrap();
    for fd in [
        reply.as_raw_fd(),
        host_reply.as_raw_fd(),
        host_requests.as_raw_fd(),
        requests.as_raw_fd(),
    ] {
        let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(
            unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) },
            0
        );
    }
    let (arm_s, arm_h) = UnixStream::pair().unwrap();
    let (binding_s, binding_h) = UnixStream::pair().unwrap();
    let mut arm = Arm::new(arm_h, true).unwrap();
    let mut native = PickerNative::new(host_requests, host_reply);
    let mut host = HostLink::new(binding_h).unwrap();
    let mut service = ServiceLink::new(binding_s).unwrap();
    let who = VerifiedDashboardSession::from_verified_digest([0x44; 32]);
    let mut dispatcher = NativeBrowse::bind(
        Picker::new(Arm::new(arm_s, false).unwrap(), reply, requests, [0x66; 16]),
        who,
        gesture(1).view,
    );
    let now = Instant::now();
    host.browse(gesture(1)).unwrap();
    assert!(host.poll_reply().unwrap().is_none());
    service.tick(&mut dispatcher, Some(who), now).unwrap();
    let offer = arm.step().unwrap().unwrap();
    assert_eq!(
        host.poll_reply().unwrap(),
        Some(Reply::Bound(gesture(1), offer))
    );
    arm.acknowledge_from_native(offer).unwrap();
    arm.step().unwrap();
    service.tick(&mut dispatcher, Some(who), now).unwrap();
    let request = native.poll_request().unwrap().unwrap();
    native
        .answer(request, NativeChoice::Selected(chosen))
        .unwrap();
    assert!(native.flush_reply().unwrap());
    service.tick(&mut dispatcher, Some(who), now).unwrap();
    assert!(matches!(host.poll_reply().unwrap(),Some(Reply::Selected(g,_)) if g==gesture(1)));
    dispatcher
        .take_save_alias(gesture(2), who, alias, profile, now)
        .unwrap()
}
fn config_fixture() -> (PathBuf, PathBuf, PathBuf, Vec<u8>, Vec<u8>) {
    let profile = PathBuf::from(
        std::env::var_os("RELAI_ROTATION_WRITER_PROFILE").expect("isolated fixture required"),
    );
    assert!(
        profile.is_absolute()
            && profile
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("rotation-owned-")
    );
    let source = profile.join("selected folder");
    let config = profile.join("config.json");
    let bak = config.with_extension("json.bak");
    let before = fs::read(&config).unwrap();
    let prev_backup = fs::read(&bak).unwrap();
    assert_ne!(before, prev_backup);
    (profile, source, config, before, prev_backup)
}
fn blockers() -> (
    Box<dyn FnOnce() + Send>,
    oneshot::Receiver<()>,
    mpsc::Sender<()>,
) {
    let (t, r) = oneshot::channel();
    let (resume, wait) = mpsc::channel();
    (
        Box::new(move || {
            t.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(6)).unwrap();
        }),
        r,
        resume,
    )
}
async fn block_enter(r: oneshot::Receiver<()>) {
    tokio::time::timeout(Duration::from_secs(5), r)
        .await
        .unwrap()
        .unwrap();
}
async fn answer(job: &mut NativeWriteJob) -> NativeCreateResult {
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        match job.poll_reply() {
            NativeWritePoll::Ready(r) => return r,
            NativeWritePoll::Pending if Instant::now() < until => tokio::task::yield_now().await,
            _ => panic!("no terminal authoritatively observed"),
        }
    }
}
async fn drained(job: &mut NativeWriteJob) -> NativeWritePoll<NativeWriteDrain> {
    let until = Instant::now() + Duration::from_secs(4);
    loop {
        match job.poll_drained() {
            NativeWritePoll::Pending if Instant::now() < until => tokio::task::yield_now().await,
            other => return other,
        }
    }
}
fn current_row(events: &Events) -> Value {
    let data = events.snapshot(None);
    assert_eq!(data["ok"], true);
    data["config"]["workspaces"].as_array().unwrap().iter()
        .find(|row| row["alias"] == "native.test").cloned().unwrap_or(Value::Null)
}
fn stock_case(label: &str, expected: bool, result: NativeCreateResult, row: Value, choice: &Path) {
    println!("NATIVE_CREATE_STOCK_CASE:{}", json!({
        "label": label, "expected": expected, "mutation": result.reply(),
        "row": row, "sources": [choice],
    }));
}
#[test]
fn definite_failure_requires_no_primary_attempt_even_when_os_return_is_error() {
    for proof in [PrimaryReceipt::Attempted, PrimaryReceipt::Published] {
        let result = NativeCreateResult::settled(
            Err(std::io::Error::other("never expose raw filesystem detail").into()),
            proof, None,
        );
        assert!(matches!(result, NativeCreateResult::Unknown));
        assert_eq!(result.reply()["outcomeUnknown"], true);
    }
}

fn no_pin_on(d: &Path) -> bool {
    // No arbitrary files are read. Count only any open fd exactly pointing
    // to this fixture-selected O_PATH directory.
    !fs::read_dir("/proc/self/fd")
        .unwrap()
        .any(|item| fs::read_link(item.unwrap().path()).is_ok_and(|link| link == d))
}

#[test]
#[ignore = "disposable fixture only"]
fn rotation_modal_worker_real_config_publication_and_worker_settlement() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let scenario = std::env::var("RELAI_ROTATION_WRITER_CASE").unwrap();
        let (home, chosen, config, before, before_backup) = config_fixture();
        let backup = config.with_extension("json.bak");
        let location = ConfigLocation::from_process().unwrap();
        assert_eq!(location.config_path(), config);
        let config_value = location.read().unwrap();
        let overview = Arc::new(Overview::new(
            config_value,
            config.clone(),
            home.clone(),
            "fixture-overview".into(),
            32411,
            &[],
            0,
            None,
        ));
        let events = Events::new(Arc::clone(&overview), None, "fixture-stream".into());
        let writes = WorkspaceWrites::new(location);
        let mut document = Some(OwnedPeerLease::new());
        let modal = OwnedModalWrite::for_registered_view(
            gesture(2).view,
            document.as_ref().unwrap().observer(),
        );
        let typed = choice(&home, &chosen, "native.test");

        if scenario == "wrong-gesture" {
            assert!(matches!(
                writes.start_rotating_native_create(&modal, gesture(3), typed, Some(events)),
                ScopedNativeCreate::Rejected
            ));
            assert_eq!(writes.slot.available_permits(), 1);
            assert_eq!(fs::read(&config).unwrap(), before);
            assert_eq!(fs::read(&backup).unwrap(), before_backup);
            return;
        }
        if scenario == "ordinary-busy" {
            let permit = Arc::clone(&writes.slot).try_acquire_owned().unwrap();
            assert!(matches!(
                writes.start_rotating_native_create(&modal, gesture(2), typed, Some(events)),
                ScopedNativeCreate::Busy
            ));
            drop(permit);
            assert_eq!(fs::read(&config).unwrap(), before);
            assert_eq!(fs::read(&backup).unwrap(), before_backup);
            return;
        }

        if scenario == "legacy-one-shot" {
            let crate::workspace_write::StartNativeCreate::Running(answer) = writes
                .start_native_create(typed, Some(events), document.as_ref().unwrap().observer())
            else {
                panic!("legacy launch");
            };
            let result = tokio::time::timeout(Duration::from_secs(4), answer)
                .await
                .unwrap()
                .unwrap();
            assert!(matches!(result, NativeCreateResult::Saved));
            let saved: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
            assert_eq!(
                saved["workspaces"]["native.test"]["sourcePaths"],
                json!([chosen])
            );
            assert_eq!(fs::read(&backup).unwrap(), before);
            return;
        }

        if scenario == "native-ack-before-primary" || scenario == "legacy-native-ack-before-primary" {
            use std::os::unix::fs::{MetadataExt, symlink};
            let sentinel = home.join("backup-decoy");
            fs::write(&sentinel, b"private disposable backup sentinel").unwrap();
            fs::remove_file(&backup).unwrap();
            symlink(&sentinel, &backup).unwrap();
            let identity = |p: &Path| {
                let m = fs::symlink_metadata(p).unwrap();
                (m.dev(), m.ino(), m.mode(), m.mtime(), m.mtime_nsec())
            };
            let original = [identity(&config), identity(&backup), identity(&sentinel)];
            let result = if scenario.starts_with("legacy-") {
                let crate::workspace_write::StartNativeCreate::Running(response) = writes
                    .start_native_create(typed, Some(Arc::clone(&events)), document.as_ref().unwrap().observer())
                else {panic!("legacy fixture launch");};
                tokio::time::timeout(Duration::from_secs(4),response).await.unwrap().unwrap()
            } else {
                let ScopedNativeCreate::Running(mut job) = writes.start_rotating_native_create(
                    &modal, gesture(2), typed, Some(Arc::clone(&events)),
                ) else {panic!("rotating fixture launch");};
                let result=answer(&mut job).await;
                assert!(matches!(drained(&mut job).await, NativeWritePoll::Ready(_)));
                let no_replay = choice(&home, &chosen, "still.not.permitted");
                assert!(matches!(writes.start_rotating_native_create(
                    &modal, gesture(2), no_replay, Some(Arc::clone(&events))),
                    ScopedNativeCreate::Rejected
                ));
                result
            };
            assert!(matches!(result,NativeCreateResult::Storage));
            assert_eq!(result.reply(),json!({"ok":false,"error":"The project could not be saved to the local configuration."}));
            assert_eq!(fs::read(&config).unwrap(),before);
            assert_eq!(fs::read_link(&backup).unwrap(),sentinel);
            assert_eq!(fs::read(&sentinel).unwrap(),b"private disposable backup sentinel");
            assert_eq!([identity(&config),identity(&backup),identity(&sentinel)],original);
            assert_eq!(current_row(&events),Value::Null);
            assert!(no_pin_on(&chosen));
            stock_case(&scenario,false,result,Value::Null,&chosen);
            return;
        }

        if scenario == "native-ack-missing-projection" {
            // Deliberately withhold the real live catalog sink, not the
            // authenticated native one-use selection or the config writer.
            let ScopedNativeCreate::Running(mut job) = writes.start_rotating_native_create(
                &modal, gesture(2), typed, None,
            ) else {panic!("fixture launch");};
            let result=answer(&mut job).await;
            assert!(matches!(result,NativeCreateResult::Unknown));
            assert!(matches!(drained(&mut job).await,NativeWritePoll::Ready(_)));
            let disk: Value=serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
            assert_eq!(disk["workspaces"]["native.test"]["path"],json!(chosen));
            assert_eq!(disk["workspaces"]["native.test"]["sourcePaths"],json!([chosen]));
            assert_eq!(fs::read(&backup).unwrap(),before);
            assert_eq!(current_row(&events),Value::Null);
            assert!(no_pin_on(&chosen));
            let no_replay = choice(&home, &chosen, "still.not.permitted");
            assert!(matches!(writes.start_rotating_native_create(
                &modal,gesture(2),no_replay,Some(Arc::clone(&events))),
                ScopedNativeCreate::Rejected
            ));
            stock_case(&scenario,false,result,Value::Null,&chosen);
            return;
        }

        if scenario == "faulted-worker" {
            let ScopedNativeCreate::Running(mut job) = writes.start_rotating_inner(
                &modal,
                gesture(2),
                typed,
                Some(events),
                Hooks {
                    before_claim: None,
                    after_persist: Some(Box::new(|| panic!("fixture: post-write worker fault"))),
                },
            ) else {
                panic!("fault fixture not started");
            };
            assert!(matches!(
                answer(&mut job).await,
                NativeCreateResult::Unknown
            ));
            assert!(matches!(drained(&mut job).await, NativeWritePoll::Lost));
            assert!(matches!(
                job.poll_drained(),
                NativeWritePoll::AlreadyObserved
            ));
            let permit = Arc::clone(&writes.slot).try_acquire_owned().unwrap();
            drop(permit);
            assert!(no_pin_on(&chosen));
            let saved: Value = serde_json::from_slice(&fs::read(&config).unwrap()).unwrap();
            assert_eq!(
                saved["workspaces"]["native.test"]["sourcePaths"],
                json!([chosen])
            );
            assert_eq!(fs::read(&backup).unwrap(), before);
            return;
        }

        let (point, entered, releaser) = blockers();
        let earlier = matches!(scenario.as_str(), "before-publish" | "lost-document");
        let hooks = if earlier {
            Hooks {
                before_claim: Some(point),
                after_persist: None,
            }
        } else {
            Hooks {
                before_claim: None,
                after_persist: Some(point),
            }
        };
        let ScopedNativeCreate::Running(mut job) = writes.start_rotating_inner(
            &modal,
            gesture(2),
            typed,
            Some(Arc::clone(&events)),
            hooks,
        ) else {
            panic!("did not start");
        };
        block_enter(entered).await;
        assert_eq!(writes.slot.available_permits(), 0);
        assert!(Arc::clone(&writes.slot).try_acquire_owned().is_err());
        assert!(matches!(job.poll_reply(), NativeWritePoll::Pending));
        assert!(matches!(job.poll_drained(), NativeWritePoll::Pending));
        let already_published = fs::read(&config).unwrap();
        if earlier {
            assert_eq!(already_published, before);
            assert_eq!(fs::read(&backup).unwrap(), before_backup);
        } else {
            let saved: Value = serde_json::from_slice(&already_published).unwrap();
            assert_eq!(
                saved["workspaces"]["native.test"]["sourcePaths"],
                json!([chosen])
            );
            assert_eq!(fs::read(&backup).unwrap(), before);
            assert!(no_pin_on(&chosen));
        }

        match scenario.as_str() {
            "lost-reply" => job.abandon_reply(),
            "lost-document" => {
                drop(document.take());
            }
            "before-publish" | "after-publish" => modal.revoke(),
            "normal" => {}
            _ => panic!("unexpected fixture case"),
        }
        // A gone response receiver/revoked modal still cannot produce drain
        // while hooks demonstrate actual worker + write semaphore held.
        assert!(matches!(job.poll_drained(), NativeWritePoll::Pending));
        assert_eq!(writes.slot.available_permits(), 0);
        releaser.send(()).unwrap();
        if scenario != "lost-reply" {
            let r = answer(&mut job).await;
            if scenario == "after-publish" || scenario == "normal" {
                let presented=current_row(&events);
                assert_eq!(presented["path"],json!(chosen));
                assert_eq!(presented["sourcePaths"],json!([chosen]));
                stock_case(&scenario,true,r,presented,&chosen);
            }
            assert!(match scenario.as_str() {
                "before-publish" | "lost-document" => matches!(r, NativeCreateResult::ChoiceLost),
                "after-publish" => matches!(r, NativeCreateResult::Unknown),
                "normal" => matches!(r, NativeCreateResult::Saved),
                _ => false,
            });
        } else {
            assert!(matches!(job.poll_reply(), NativeWritePoll::AlreadyObserved));
        }
        let NativeWritePoll::Ready(receipt) = drained(&mut job).await else {
            panic!("no real worker drain");
        };
        assert_eq!(receipt.gesture(), gesture(2));
        assert!(matches!(
            job.poll_drained(),
            NativeWritePoll::AlreadyObserved
        ));
        // Isolated proof: a caller observing receipt can actually acquire
        // the same ordinary-write semaphore, without guessing a sleep.
        let ordinary = Arc::clone(&writes.slot).try_acquire_owned().unwrap();
        drop(ordinary);
        assert!(no_pin_on(&chosen));
        let second = choice(&home, &chosen, "not.permitted");
        assert!(matches!(
            writes.start_rotating_native_create(&modal, gesture(2), second, None),
            ScopedNativeCreate::Rejected
        ));
        if earlier {
            assert_eq!(fs::read(&config).unwrap(), before);
            assert_eq!(fs::read(&backup).unwrap(), before_backup);
            assert!(
                !overview
                    .probe_workspace_states()
                    .contains_key("native.test")
            );
        } else {
            assert_eq!(fs::read(&config).unwrap(), already_published);
            assert_eq!(fs::read(&backup).unwrap(), before);
            assert!(
                overview
                    .probe_workspace_states()
                    .contains_key("native.test")
            );
            assert!(
                !overview
                    .probe_workspace_states()
                    .contains_key("not.permitted")
            );
        }
    });
}
