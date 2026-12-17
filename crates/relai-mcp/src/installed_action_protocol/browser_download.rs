//! The installed owner decides whether to start the browser transfer and,
//! separately, whether to publish that exact staged file. The service retains
//! the attributed tab, driver stream and scoped no-clobber file handles.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
    ui_stop::{Interaction, round_trip, ui_timeout},
};
use crate::{live_read::LiveReadProfile, workspace};
use relai_config_domain::config::trim;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    io::{BufRead, Write},
    os::unix::fs::MetadataExt,
};

const DENIED: &str = "NATIVE_BROWSER_DOWNLOAD_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const SAFE_INTEGER: u64 = (1 << 53) - 1;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
    path: String,
    interaction: Interaction,
    root_dev: String,
    root_ino: String,
}

pub struct Intent<'a> {
    path: &'a str,
    interaction: Interaction,
    timeout: u64,
    check: &'a dyn Fn() -> Result<(), &'static str>,
}

fn relative(path: &str) -> bool {
    !path.is_empty()
        && trim(path) == path
        && path.encode_utf16().count() <= 512
        && !path.contains(['\\', ':', '\0'])
        && !path.split('/').any(|part| part.is_empty() || part == "..")
}

impl LiveReadProfile {
    pub fn prepare_installed_browser_download(
        self,
        mut args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let timeout = ui_timeout(&mut args)?;
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if scope.action != "download"
            || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
            || !relative(&scope.path)
        {
            return Err(INVALID);
        }
        if !relai_work::read_authority::fingerprint_valid(principal)
            || !aliases.contains(&scope.workspace)
        {
            return Err("AUTHORIZATION_DENIED");
        }
        Ok(InstalledAction::Ready(InstalledPreparedAction {
            scope: InstalledPreparedScope {
                workspace_alias: scope.workspace.clone(),
                work_id: scope.work,
                work_phase: WorkPhase::Host,
                clear_revision: scope.clear_revision,
            },
            execute: Box::new(move |_, channel| {
                // Never accept a request-supplied root. The configured primary
                // must be the same directory the host authorized for writing.
                let check = || {
                    self.with_verified_state(|_, _, config| {
                        let ws =
                            workspace::resolve(config, &scope.workspace).map_err(|_| DENIED)?;
                        let root = ws.root.metadata().map_err(|_| DENIED)?;
                        if ws.alias != scope.workspace
                            || !root.is_dir()
                            || root.dev().to_string() != scope.root_dev
                            || root.ino().to_string() != scope.root_ino
                        {
                            return Err(DENIED);
                        }
                        Ok(())
                    })
                };
                check()?;
                channel.started()?;
                channel.browser_download(
                    &scope.workspace,
                    &Intent {
                        path: &scope.path,
                        interaction: scope.interaction,
                        timeout,
                        check: &check,
                    },
                )
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host<T> {
    version: u8,
    request_id: String,
    browser_download: T,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Staged {
    ordinal: u8,
    bytes: u64,
    sha256: String,
    filename_sha256: String,
    filename_units: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Published {
    ordinal: u8,
    bytes: u64,
    linked: bool,
}

fn digest(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    intent: &Intent<'_>,
) -> ActionResult {
    let path_sha = format!("{:x}", Sha256::digest(intent.path.as_bytes()));
    let plan = json!({"version":VERSION,"requestId":id,
        "browserDownloadRequest":{"ordinal":0,"pathSha256":path_sha,
            "interaction":intent.interaction,"timeoutMs":intent.timeout}});
    let first: Host<Staged> = round_trip(input, output, &plan, DENIED)?;
    let stage = first.browser_download;
    if first.version != VERSION
        || first.request_id != id
        || stage.ordinal != 0
        || stage.bytes > SAFE_INTEGER
        || !digest(&stage.sha256)
        || !digest(&stage.filename_sha256)
        || !(1..=255).contains(&stage.filename_units)
    {
        return Err(DENIED);
    }

    // A completed stream is not a commit. Revoked Work/tab or changed
    // profile custody must prevent the independent no-overwrite link.
    (intent.check)()?;
    let publish = json!({"version":VERSION,"requestId":id,
        "browserDownloadRequest":{"ordinal":1,"pathSha256":path_sha,"stage":stage}});
    let second: Host<Published> = round_trip(input, output, &publish, DENIED)?;
    let proof = second.browser_download;
    if second.version != VERSION
        || second.request_id != id
        || proof.ordinal != 1
        || !proof.linked
        || proof.bytes != stage.bytes
    {
        return Err(DENIED);
    }
    (intent.check)()?;
    Ok(
        json!({"ok":true,"workspace":alias,"action":"download","changed":true,
        "path":intent.path,"bytes":stage.bytes,"sha256":stage.sha256,
        "filenameSha256":stage.filename_sha256}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_is_not_publication() {
        let stage = json!({"ordinal":0,"bytes":5,"sha256":"a".repeat(64),
            "filenameSha256":"b".repeat(64),"filenameUnits":7});
        let published = json!({"ordinal":1,"bytes":5,"linked":true});
        let transact = |first: &Value, second: &Value, valid: bool, count: usize| {
            let mut input = Vec::new();
            for facts in [first, second] {
                let ack = json!({"version":VERSION,"requestId":"x","browserDownload":facts});
                writeln!(input, "{ack}").unwrap();
            }
            let mut output = Vec::new();
            let intent = Intent {
                path: "reports/file.txt",
                interaction: Interaction::Click,
                timeout: 1000,
                check: &|| if valid { Ok(()) } else { Err(DENIED) },
            };
            let result = run(&mut input.as_slice(), &mut output, "x", "demo", &intent);
            let orders: Vec<Value> = output
                .as_slice()
                .lines()
                .map(|s| serde_json::from_str(&s.unwrap()).unwrap())
                .collect();
            assert_eq!(orders.len(), count);
            if count == 2 {
                assert_eq!(&orders[1]["browserDownloadRequest"]["stage"], first);
            }
            result
        };
        let ok = transact(&stage, &published, true, 2).unwrap();
        assert_eq!(ok["path"], "reports/file.txt");
        assert_eq!(ok["sha256"], stage["sha256"]);
        assert!(transact(&stage, &published, false, 1).is_err());
        for (field, bad) in [
            ("ordinal", json!(1)),
            ("bytes", json!(SAFE_INTEGER + 1)),
            ("sha256", json!("A".repeat(64))),
            ("filenameUnits", json!(256)),
            ("path", json!("other")),
        ] {
            let mut invalid = stage.clone();
            invalid[field] = bad;
            assert!(transact(&invalid, &published, true, 1).is_err());
        }
        for (field, bad) in [
            ("linked", json!(false)),
            ("bytes", json!(6)),
            ("ordinal", json!(0)),
        ] {
            let mut invalid = published.clone();
            invalid[field] = bad;
            assert!(transact(&stage, &invalid, true, 2).is_err());
        }
        for path in [
            "",
            "/absolute",
            "dir/../out",
            "source:2/out",
            "a\\b",
            "dir//out",
        ] {
            assert!(!relative(path));
        }
    }
}
