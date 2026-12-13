use super::*;
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::{MetadataExt, PermissionsExt, symlink},
};

fn request() -> Value {
    json!({"workspace":"p","action":"checkpoint"})
}

fn payload() -> String {
    let hash = "a".repeat(64);
    format!(
        r#"{{"workspace":"p","ok":true,"reviewedScope":"workspace","reviewScope":"workspace","staged":false,"redactSensitive":false,"exitCode":0,"sensitiveValuesReturned":false,"diff":"café 雪\n\ud800","reviewHash":"{hash}","reviewedFiles":["notes"],"sensitiveReview":[]}}"#
    )
}

fn record() -> Record {
    select(request().as_object().unwrap())
        .unwrap()
        .issue("p", "/project", &payload())
        .unwrap()
}

fn state() -> (tempfile::TempDir, File) {
    let dir = tempfile::tempdir().unwrap();
    fs::set_permissions(dir.path(), Permissions::from_mode(0o700)).unwrap();
    let profile = File::open(dir.path()).unwrap();
    (dir, profile)
}

#[test]
fn public_checkpoint_scope_never_widens_or_accepts_private_fields() {
    let mut base = request();
    assert_eq!(
        select(base.as_object().unwrap()).unwrap().scope,
        "workspace"
    );
    base["scope"] = json!("task");
    assert!(select(base.as_object().unwrap()).is_err());
    base["work_id"] = json!("bound");
    base.as_object_mut().unwrap().remove("scope");
    let task = select(base.as_object().unwrap()).unwrap();
    assert_eq!(task.scope, "task");
    assert!(task.issue("p", "/project", &payload()).is_err());
    base["scope"] = json!("workspace");
    assert_eq!(
        select(base.as_object().unwrap()).unwrap().scope,
        "workspace"
    );
    for key in [
        "checkpointId",
        "workspaceKey",
        "root",
        "payload",
        "taskProgress",
        "_taskOwnedPaths",
    ] {
        let mut invalid = base.clone();
        invalid[key] = json!("forged");
        assert!(select(invalid.as_object().unwrap()).is_err());
    }
    let selection = select(request().as_object().unwrap()).unwrap();
    for broken in [
        payload().replace("\"p\"", "\"q\""),
        payload().replace("\"ok\":true", "\"ok\":false"),
        payload().replace("\"staged\":false", "\"staged\":true"),
        payload().replace(
            "\"sensitiveValuesReturned\":false",
            "\"sensitiveValuesReturned\":true",
        ),
        payload().replace("\"ok\":true", "\"ok\":true,\"ok\":true"),
        payload().replace("\"ok\":true", "\"ok\":true,\"checkpointId\":\"untrusted\""),
    ] {
        assert!(selection.issue("p", "/project", &broken).is_err());
    }
}

#[test]
fn published_record_is_exactly_replayable_and_cannot_be_replaced() {
    let (dir, profile) = state();
    let rec = record();
    assert_ne!(record().id, rec.id);
    assert_eq!(rec.id.len(), 39);
    assert_eq!(rec.key, &format!("{:x}", Sha256::digest(b"/project"))[..32]);
    assert!(rec.bytes.contains(&payload()));
    assert!(
        rec.bytes
            .contains(&format!("{:x}", Sha256::digest(payload().as_bytes())))
    );
    let mut published = false;
    store::publish(&profile, &rec, &mut published, || Ok(())).unwrap();
    assert!(published);
    let path = dir
        .path()
        .join("review-checkpoints")
        .join(&rec.key)
        .join(format!("{}.json", rec.id));
    let meta = fs::symlink_metadata(&path).unwrap();
    assert_eq!((meta.mode() & 0o7777, meta.nlink()), (0o600, 1));
    let saved = fs::read(&path).unwrap();
    assert_eq!(saved, rec.bytes.as_bytes());
    let replay = project_saved_record(&saved, &rec.key, &rec.id).unwrap();
    assert_eq!(
        replay,
        rec.response
            .replace("\"replayed\":false", "\"replayed\":true")
    );
    let mut collision = false;
    assert!(store::publish(&profile, &rec, &mut collision, || Ok(())).is_err());
    assert!(!collision);
    assert_eq!(fs::read(&path).unwrap(), saved);
    assert_eq!(fs::metadata(path).unwrap().ino(), meta.ino());
}

#[test]
fn prewrite_loss_refuses_but_postwrite_loss_keeps_one_record_and_never_retries() {
    for after in [false, true] {
        let (dir, profile) = state();
        let rec = record();
        let mut published = false;
        let mut checks = 0;
        let result = store::publish(&profile, &rec, &mut published, || {
            checks += 1;
            if !after || checks == 2 {
                return Err("TASK_HISTORY_UNAVAILABLE");
            }
            Ok(())
        })
        .map(|_| json!({"ok":true}));
        assert!(result.is_err());
        let receipt = outcome(result, published, true);
        assert_eq!(published, after);
        if after {
            assert_eq!(receipt.unwrap_err(), UNKNOWN);
        } else {
            assert_eq!(receipt.unwrap()["ok"], false);
        }
        let bucket = dir.path().join("review-checkpoints").join(&rec.key);
        assert_eq!(fs::read_dir(bucket).unwrap().count(), usize::from(after));
    }
}

#[test]
fn linked_shared_or_replaced_shelves_are_never_accepted() {
    for mode in ["linked", "shared", "changed"] {
        let (dir, profile) = state();
        let rec = record();
        let outside = tempfile::tempdir().unwrap();
        let shelf = dir.path().join("review-checkpoints");
        if mode == "linked" {
            symlink(outside.path(), &shelf).unwrap();
        } else if mode == "shared" {
            fs::create_dir(&shelf).unwrap();
            fs::set_permissions(&shelf, Permissions::from_mode(0o755)).unwrap();
        }
        let mut published = false;
        let result = store::publish(&profile, &rec, &mut published, || {
            if mode == "changed" {
                fs::rename(&shelf, dir.path().join("old")).unwrap();
                symlink(outside.path(), &shelf).unwrap();
            }
            Ok(())
        });
        assert!(result.is_err());
        assert!(!published);
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}
