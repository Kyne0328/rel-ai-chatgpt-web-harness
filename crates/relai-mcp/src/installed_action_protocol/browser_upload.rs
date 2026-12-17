//! One configured file assigned once to the authorized tab. Only an
//! already scoped relative label and a bounded identity challenge cross the
//! channel. Chromium's handle and locator stay with the authenticated host.
use super::{InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION, WorkPhase};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile};
use relai_config_domain::config::trim;
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    fs::Metadata,
    io::{BufRead, Read, Write},
    os::unix::fs::MetadataExt,
};

const DENIED: &str = "NATIVE_BROWSER_UPLOAD_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const MAX_FRAME: u64 = 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    path: String,
    timeout_ms: Value,
}

fn timeout(value: &Value) -> Result<u64, &'static str> {
    match value {
        Value::Null => Ok(10_000),
        value => value
            .as_f64()
            .filter(|n| n.is_finite())
            .map(|n| n.floor().clamp(100.0, 30_000.0) as u64)
            .ok_or(INVALID),
    }
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_upload(
        self,
        args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "upload"
            || scope.work.as_deref().is_some_and(|id| {
                id.is_empty() || trim(id) != id || id.encode_utf16().count() > 200
            })
            || scope.work.is_some() != scope.clear_revision.is_some()
            || !(1..=544).contains(&scope.path.encode_utf16().count())
            || scope
                .path
                .split('/')
                .any(|part| part.is_empty() || part == "..")
            || scope.path.contains('\\')
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        let timeout = timeout(&scope.timeout_ms)?;
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work,
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                let bytes = self
                    .with_browser_upload(&scope.workspace, &scope.path, |file| {
                        channel.started()?;
                        channel.browser_upload(file, timeout)
                    })
                    .map_err(|_| DENIED)?;
                Ok(
                    json!({"ok":true,"workspace":scope.workspace,"action":"upload",
                    "interaction":"upload","path":scope.path,"bytes":bytes}),
                )
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host {
    version: u8,
    request_id: String,
    browser_upload: Ack,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ack {
    ordinal: u8,
    assigned: bool,
}

fn nanos(seconds: i64, fraction: i64) -> String {
    (i128::from(seconds) * 1_000_000_000 + i128::from(fraction)).to_string()
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    file: &Metadata,
    timeout: u64,
) -> Result<(), &'static str> {
    let frame = json!({"version":VERSION,"requestId":id,"browserUploadRequest":{
        "ordinal":0,"timeoutMs":timeout,"bytes":file.len(),"dev":file.dev().to_string(),
        "ino":file.ino().to_string(),"mtimeNs":nanos(file.mtime(),file.mtime_nsec()),
        "ctimeNs":nanos(file.ctime(),file.ctime_nsec())}});
    if !write_stdio_reply(output, &frame, true).map_err(|_| DENIED)? {
        return Err(DENIED);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| DENIED)?;
    if n as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(DENIED);
    }
    let received: Host = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    if received.version != VERSION
        || received.request_id != id
        || received.browser_upload.ordinal != 0
        || !received.browser_upload.assigned
    {
        return Err(DENIED);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn configured_upload_holds_its_exact_source_and_rejects_replacement() {
        use std::{fs, os::unix::fs::symlink};
        let temp = tempfile::tempdir().unwrap();
        let primary = temp.path().join("project");
        let secondary = temp.path().join("secondary");
        let state = temp.path().join("state");
        for path in [&primary, &secondary, &state] {
            fs::create_dir(path).unwrap();
        }
        let profile = fs::File::open(&state).unwrap();
        let configured = json!({"path":primary, "sourcePaths":[primary,secondary]});
        let root =
            relai_read_action::ConfiguredReadRoot::admit(&configured, &primary, &profile).unwrap();
        let private = [state];
        let source = secondary.join("inert.txt");
        fs::write(&source, b"inert").unwrap();
        let name = "source:2/inert.txt";
        assert_eq!(
            root.with_browser_upload(name, &configured, &profile, &private, |info| {
                assert_eq!(info.ino(), source.metadata().unwrap().ino());
                Ok(())
            }),
            Ok(5)
        );
        // The Upload pin may carry metadata for stock's content-reviewed
        // classes, but it cannot itself grant the browser that content.
        let reviewed = primary.join(".npmrc");
        fs::write(&reviewed, b"color=false\n").unwrap();
        symlink(".npmrc", primary.join("settings")).unwrap();
        for logical in [".npmrc", "settings"] {
            assert_eq!(
                root.with_browser_upload(logical, &configured, &profile, &private, |info| {
                    assert_eq!(info.ino(), reviewed.metadata().unwrap().ino());
                    Ok(())
                }),
                Ok(12)
            );
        }
        symlink(&source, primary.join("outside")).unwrap();
        for denied in [
            "inert.txt",
            "outside",
            "source:3/inert.txt",
            "source:2/.env",
            "source:2/../secondary/inert.txt",
            "/inert.txt",
        ] {
            assert!(
                root.with_browser_upload(denied, &configured, &profile, &private, |_| panic!(
                    "an unheld file reached assignment"
                ))
                .is_err()
            );
        }
        assert!(
            root.with_browser_upload(name, &configured, &profile, &private, |_| {
                fs::rename(&source, secondary.join("moved.txt")).unwrap();
                fs::write(&source, b"inert").unwrap();
                Ok(())
            })
            .is_err()
        );
    }

    #[test]
    fn only_the_exact_assignment_acknowledges_the_pinned_file() {
        let file = tempfile::tempfile().unwrap().metadata().unwrap();
        let receive = |reply: Value, newline: bool| {
            let mut out = Vec::new();
            let wire = if newline {
                format!("{reply}\n")
            } else {
                reply.to_string()
            };
            let result = run(&mut Cursor::new(wire), &mut out, "owned", &file, 1000);
            assert_eq!(
                serde_json::from_slice::<Value>(&out).unwrap(),
                json!({"version":VERSION,"requestId":"owned","browserUploadRequest":{
                    "ordinal":0,"timeoutMs":1000,"bytes":0,"dev":file.dev().to_string(),
                    "ino":file.ino().to_string(),"mtimeNs":nanos(file.mtime(),file.mtime_nsec()),
                    "ctimeNs":nanos(file.ctime(),file.ctime_nsec())}})
            );
            result
        };
        let frame = |ack: Value| json!({"version":VERSION,"requestId":"owned","browserUpload":ack});
        let mut valid = frame(json!({"ordinal":0,"assigned":true}));
        assert_eq!(receive(valid.clone(), true), Ok(()));
        assert_eq!(receive(valid.clone(), false), Err(DENIED));
        valid["requestId"] = json!("wrong");
        assert_eq!(receive(valid, true), Err(DENIED));
        for ack in [
            json!({"ordinal":1,"assigned":true}),
            json!({"ordinal":0,"assigned":false}),
            json!({"ordinal":0,"assigned":true,"path":"injected"}),
            json!({"ordinal":0,"assigned":true,"data":"x".repeat(1024)}),
        ] {
            assert_eq!(receive(frame(ack), true), Err(DENIED));
        }
        assert_eq!(timeout(&json!(null)), Ok(10_000));
        assert_eq!(timeout(&json!(1250.75)), Ok(1250));
        assert_eq!(timeout(&json!(30_012)), Ok(30_000));
        assert_eq!(timeout(&json!(0)), Ok(100));
    }
}
