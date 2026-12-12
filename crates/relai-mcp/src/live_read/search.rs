//! The installed text Search owner uses Read's existing profile, one-shot
//! Work settlement and queue handoff. Search never mutates the Work database.
use super::{
    LiveRead, LiveReadProfile, PreparePolicy, PreparedReadEffect, ReadPreparation, ReadTarget,
    WorkSettlementAck, profile::verify_work_read_handoff, selector, workspace_arguments,
};
use crate::{
    installed_action_protocol::{
        InstalledAction, InstalledPreparedAction, InstalledPreparedScope, WorkPhase,
    },
    search_whole::{self, LocalSearchBackend, SearchScope, SearchSource},
};
use relai_read_action::{DIRECT_ALIAS, DirectReadScope};
use serde_json::{Map, Value};
use std::{collections::BTreeSet, path::PathBuf};

const WORKSPACE: &str = "WORKSPACE_NOT_CONFIGURED";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const HANDOFF: &str = "NATIVE_WORK_HANDOFF_UNAVAILABLE";

fn normalized(args: &Map<String, Value>, alias: &str) -> Result<Map<String, Value>, &'static str> {
    let mut args = workspace_arguments(args, alias);
    if args
        .get("action")
        .and_then(Value::as_str)
        .is_some_and(|action| action.trim().is_empty())
    {
        args.remove("action");
    }
    if let Some(action) = args.get_mut("action") {
        let value = action.as_str().ok_or(INVALID)?.trim();
        if value != "text" {
            return Err(INVALID);
        }
        *action = Value::String("text".into());
    } else if args
        .get("pattern")
        .and_then(Value::as_str)
        .is_none_or(|s| s.trim().is_empty())
    {
        return Err(INVALID);
    }
    Ok(args)
}

fn configured_arguments(
    args: &Map<String, Value>,
    alias: &str,
    _: bool,
) -> Result<(), &'static str> {
    if args.contains_key("root") {
        return Err(super::DIRECT_CONFLICT);
    }
    search_whole::validate_text_arguments(&normalized(args, alias)?).map_err(|_| INVALID)
}

fn direct_arguments(
    args: &Map<String, Value>,
    _: &DirectReadScope,
    _: bool,
) -> Result<(), &'static str> {
    let root = selector(args, "root", INVALID)?.ok_or("DIRECT_FILESYSTEM_ROOT_REQUIRED")?;
    if root.encode_utf16().count() > 1000 {
        return Err(INVALID);
    }
    search_whole::validate_text_arguments(&normalized(args, DIRECT_ALIAS)?).map_err(|_| INVALID)
}

fn check_claim(
    actor: &LiveRead<'_>,
    effect: &PreparedReadEffect,
    request_id: &str,
) -> Result<(), &'static str> {
    if let Some(id) = effect.work_id() {
        verify_work_read_handoff(actor.work_db.as_deref().ok_or(HANDOFF)?, id, request_id)?;
    }
    Ok(())
}

impl LiveReadProfile {
    pub fn prepare_search(
        self,
        args: &Map<String, Value>,
        principal: &str,
        aliases: &BTreeSet<String>,
        connector: bool,
        bound_process: fn() -> Result<(), &'static str>,
    ) -> Result<InstalledAction, &'static str> {
        let aliases = aliases.clone();
        let policy = PreparePolicy {
            configured: configured_arguments,
            direct: Some(direct_arguments),
        };
        let prepared = self.prepare_with_policy(args, principal, &aliases, connector, policy)?;
        let args = args.clone();
        match prepared {
            ReadPreparation::Ready(effect) => Ok(InstalledAction::Ready(self.search_action(
                effect,
                aliases,
                args,
                bound_process,
            )?)),
            ReadPreparation::NeedsSettlement(pending) => Ok(InstalledAction::WorkScope {
                intent: pending.work_intent().clone(),
                settle: Box::new(move |receipt| {
                    let ack = serde_json::from_value::<WorkSettlementAck>(receipt)
                        .map_err(|_| "NATIVE_WORK_SETTLEMENT_UNAVAILABLE")?;
                    let effect = self.prepare_settled_read(pending, ack, &aliases)?;
                    self.search_action(effect, aliases, args, bound_process)
                }),
            }),
        }
    }

    fn search_action(
        self,
        effect: PreparedReadEffect,
        aliases: BTreeSet<String>,
        args: Map<String, Value>,
        bound_process: fn() -> Result<(), &'static str>,
    ) -> Result<InstalledPreparedAction, &'static str> {
        if effect.is_terminal_reference() {
            return Err("TASK_NOT_ACTIVE");
        }
        let scheduling = InstalledPreparedScope {
            workspace_alias: effect.workspace().to_owned(),
            work_id: effect.work_id().map(str::to_owned),
            work_phase: if effect.work_id().is_some() {
                WorkPhase::Active
            } else {
                WorkPhase::Independent
            },
            clear_revision: effect.clear_revision(),
        };
        let mut ready = normalized(&args, effect.workspace())?;
        if matches!(&effect.target, ReadTarget::Direct(_)) {
            let root =
                selector(&args, "root", INVALID)?.ok_or("DIRECT_FILESYSTEM_ROOT_REQUIRED")?;
            ready.insert("root".into(), Value::String(root.to_owned()));
        }
        Ok(InstalledPreparedAction {
            scope: scheduling,
            execute: Box::new(move |request_id, channel| {
                self.with_actor(
                    effect.work_id().is_some(),
                    &effect.fingerprint,
                    &aliases,
                    effect.connector,
                    |actor, config| {
                        check_claim(actor, &effect, request_id)?;
                        effect.verify(actor, config, false)?;
                        let result = (|| {
                            bound_process()?;
                            channel.started()?;
                            let mut run =
                                |roots: &[(&std::path::Path, &std::fs::File)],
                                 private: &BTreeSet<PathBuf>,
                                 context: Option<&Value>| {
                                    let labels = (0..roots.len())
                                        .map(|i| {
                                            let id = format!("search:{}", i + 1);
                                            if i == 0 {
                                                SearchSource::primary(id)
                                            } else {
                                                SearchSource::secondary(i + 1, id)
                                            }
                                        })
                                        .collect::<Result<Vec<_>, _>>()?;
                                    let scope = if let Some(path) = ready.get("root") {
                                        SearchScope::direct(
                                            path.as_str().ok_or(INVALID)?.to_owned(),
                                            labels,
                                        )?
                                    } else {
                                        SearchScope::configured(
                                            effect.workspace().to_owned(),
                                            labels,
                                        )?
                                    };
                                    let include =
                                        path_list(context.and_then(|c| c.get("includeRoots")))?;
                                    let exclude =
                                        path_list(context.and_then(|c| c.get("excludePaths")))?;
                                    let mut backend = LocalSearchBackend::from_held_sources(
                                        scope.sources(),
                                        roots,
                                        &include,
                                        &exclude,
                                        private,
                                    )?;
                                    backend.admit_collection_policy()?;
                                    let outcome = search_whole::call_installed(
                                        &mut backend,
                                        &scope,
                                        &ready,
                                        effect.work_id().is_some(),
                                        channel,
                                    );
                                    backend.verify_sources()?;
                                    outcome
                                };
                            match &effect.target {
                                ReadTarget::Configured { workspace, root } => {
                                    let configured = &config["workspaces"][&workspace.alias];
                                    root.with_search_sources(
                                        configured,
                                        actor.profile,
                                        self.search_private_paths(),
                                        |roots, private| {
                                            run(roots, private, Some(&configured["context"]))
                                        },
                                    )
                                }
                                ReadTarget::Direct(scope) => scope
                                    .with_search_source(actor.profile, |root, file, private| {
                                        run(&[(root, file)], private, None)
                                    }),
                            }
                        })();
                        check_claim(actor, &effect, request_id)?;
                        effect.verify(actor, config, false)?;
                        // The outer verified actor checks profile and history even if Search failed.
                        Ok(result)
                    },
                )?
            }),
        })
    }
}

fn path_list(value: Option<&Value>) -> Result<Vec<String>, &'static str> {
    let Some(value) = value else {
        return Ok(Vec::new());
    };
    let values = value.as_array().ok_or(WORKSPACE)?;
    if values.len() > 512 {
        return Err(WORKSPACE);
    }
    values
        .iter()
        .map(|v| {
            let raw = v.as_str().ok_or(WORKSPACE)?.trim();
            let raw = raw.strip_prefix("./").unwrap_or(raw).trim_end_matches('/');
            if raw.is_empty()
                || raw.len() > 256
                || raw.chars().any(char::is_control)
                || raw.contains('\\')
                || raw.split('/').any(|p| p == ".." || p == ".")
            {
                return Err(WORKSPACE);
            }
            Ok(raw.to_owned())
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::open_live_profile;
    use super::*;
    use relai_config_domain::ConfigLocation;
    use relai_work::read_authority::{Connection, SEAL_PREFIX};
    use serde_json::json;
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        os::unix::fs::{DirBuilderExt, PermissionsExt},
    };
    const PRINCIPAL: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";
    const REQUEST: &str = "12345678-1234-4123-8123-123456789abc";
    const WORK: &str = "search_fixture";
    struct Fixture {
        _root: tempfile::TempDir,
        location: ConfigLocation,
        root: PathBuf,
        state: PathBuf,
    }
    impl Fixture {
        fn new() -> Self {
            let temp = tempfile::tempdir().unwrap();
            let root = temp.path().join("project");
            let secondary = temp.path().join("secondary");
            let state = temp.path().join("state");
            let home = temp.path().join("home");
            for dir in [&root, &secondary, &state, &home] {
                fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
            }
            for (file, text) in [
                ("visible.txt", "marker primary\n"),
                ("hidden.txt", "marker hidden\n"),
                ("configured-hidden.txt", "marker excluded\n"),
                ("audit.txt", "marker private\n"),
                (".relaiignore", "hidden.txt\n"),
            ] {
                fs::write(root.join(file), text).unwrap();
            }
            fs::write(secondary.join("other.txt"), "marker secondary\n").unwrap();
            let config = temp.path().join("config.json");
            fs::write(
                &config,
                json!({"version":7,"stateDir":state,"projectAccess":{"directFilesystem":true},
                "auditLogPath":root.join("audit.txt"),"workspaces":{"repo":{
                    "path":root.join("."),"sourcePaths":[root,secondary],
                    "context":{"excludePaths":["configured-hidden.txt"]}}}})
                .to_string(),
            )
            .unwrap();
            fs::set_permissions(&config, fs::Permissions::from_mode(0o600)).unwrap();
            let location = ConfigLocation::from_parts(
                home,
                temp.path().to_owned(),
                Some(config.into_os_string()),
                None,
            )
            .unwrap();
            Self {
                _root: temp,
                location,
                root,
                state,
            }
        }
        fn prepare(&self, work: bool) -> Result<InstalledPreparedAction, &'static str> {
            let mut args =
                json!({"workspace":"repo","pattern":"marker","fixed":true,"mode":"compact"});
            if work {
                args["work_id"] = json!(WORK);
            }
            match open_live_profile(&self.location)?.prepare_search(
                args.as_object().unwrap(),
                PRINCIPAL,
                &BTreeSet::from(["repo".to_owned()]),
                false,
                || Ok(()),
            )? {
                InstalledAction::Ready(prepared) => Ok(prepared),
                _ => Err("EXPECTED_READY"),
            }
        }
        fn work(&self) -> Connection {
            let db = Connection::open(self.state.join("durable-state.sqlite")).unwrap();
            db.execute_batch("PRAGMA journal_mode=WAL;
                CREATE TABLE state_meta(key TEXT PRIMARY KEY,value TEXT NOT NULL) STRICT;
                INSERT INTO state_meta VALUES ('schema_version','2'),('extension_schema_version','6'),
                    ('task_history_read_settlement_v1','1'),('task_history_clear_revision_v1','0');
                CREATE TABLE task_history(id TEXT PRIMARY KEY,updated_at_ms INTEGER NOT NULL,payload TEXT NOT NULL) STRICT;
                CREATE TABLE task_history_summaries(id TEXT PRIMARY KEY,updated_at_ms INTEGER NOT NULL,status TEXT NOT NULL,workspace TEXT NOT NULL,payload TEXT NOT NULL) STRICT;
                CREATE TABLE work_read_handoff_leases_v1(work_id TEXT PRIMARY KEY,token TEXT NOT NULL UNIQUE) STRICT;").unwrap();
            let payload = json!({"version":3,"id":WORK,"taskId":WORK,"sessionId":WORK,
                "principalFingerprint":PRINCIPAL,"workspace":"repo","status":"running"})
            .to_string();
            db.execute("INSERT INTO task_history VALUES(?1,1,?2)", [WORK, &payload])
                .unwrap();
            db.execute(
                "INSERT INTO task_history_summaries VALUES(?1,1,'running','repo',?2)",
                [WORK, &payload],
            )
            .unwrap();
            db.execute(
                "INSERT INTO state_meta VALUES(?1,?2)",
                [
                    format!("{SEAL_PREFIX}{WORK}"),
                    format!("v1:1:{:x}", Sha256::digest(payload.as_bytes())),
                ],
            )
            .unwrap();
            db
        }
    }
    #[test]
    fn independent_constructs_only_after_go_and_never_opens_work() {
        let fixture = Fixture::new();
        let prepared = fixture.prepare(false).unwrap();
        assert_eq!(prepared.scope.workspace_alias, "repo");
        assert!(prepared.scope.work_id.is_none());
        // Collection policy must not be read before the effect boundary.
        fs::write(fixture.root.join(".relaiignore"), b"../invalid\n").unwrap();
        assert_eq!(
            (prepared.execute)(REQUEST, &mut || Err("STOPPED")),
            Err("STOPPED")
        );
        fs::write(fixture.root.join(".relaiignore"), "hidden.txt\n").unwrap();
        let out = (fixture.prepare(false).unwrap().execute)(REQUEST, &mut || Ok(())).unwrap();
        let paths = out["matches"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["path"].as_str().unwrap())
            .collect::<Vec<_>>();
        assert_eq!(paths, ["visible.txt", "source:2/other.txt"]);
        assert!(!fixture.state.join("durable-state.sqlite").exists());
    }
    #[test]
    fn work_requires_same_claim_and_rechecks_before_disclosure() {
        let fixture = Fixture::new();
        let db = fixture.work();
        let prepared = fixture.prepare(true).unwrap();
        let mut began = false;
        assert_eq!(
            (prepared.execute)(REQUEST, &mut || {
                began = true;
                Ok(())
            }),
            Err("NATIVE_WORK_HANDOFF_UNAVAILABLE")
        );
        assert!(!began);
        db.execute(
            "INSERT INTO work_read_handoff_leases_v1 VALUES(?1,?2)",
            [WORK, REQUEST],
        )
        .unwrap();
        let body = (fixture.prepare(true).unwrap().execute)(REQUEST, &mut || Ok(())).unwrap();
        assert_eq!(body["matchCount"], 2);
        assert_eq!(
            db.query_row("SELECT token FROM work_read_handoff_leases_v1", [], |r| {
                r.get::<_, String>(0)
            })
            .unwrap(),
            REQUEST
        );
        let prepared = fixture.prepare(true).unwrap();
        assert_eq!(
            (prepared.execute)(REQUEST, &mut || {
                db.execute("DELETE FROM work_read_handoff_leases_v1", [])
                    .unwrap();
                Ok(())
            }),
            Err("NATIVE_WORK_HANDOFF_UNAVAILABLE")
        );
    }
    #[test]
    fn profile_replacement_and_request_roots_never_start() {
        let fixture = Fixture::new();
        let args = json!({"workspace":"repo","root":"/untrusted","pattern":"marker"});
        assert_eq!(
            open_live_profile(&fixture.location)
                .unwrap()
                .prepare_search(
                    args.as_object().unwrap(),
                    PRINCIPAL,
                    &BTreeSet::from(["repo".into()]),
                    false,
                    || Ok(()),
                )
                .err(),
            Some("DIRECT_FILESYSTEM_SCOPE_CONFLICT")
        );
        let prepared = fixture.prepare(false).unwrap();
        let path = fixture.location.absolute_path();
        let copy = path.with_extension("old");
        fs::rename(path, &copy).unwrap();
        fs::copy(copy, path).unwrap();
        let mut began = false;
        assert!(
            (prepared.execute)(REQUEST, &mut || {
                began = true;
                Ok(())
            })
            .is_err()
        );
        assert!(!began);
    }

    #[test]
    fn direct_requires_host_authority_and_pins_the_selected_root_through_go() {
        let f = Fixture::new();
        let root = f._root.path().join("secondary");
        let args = json!({"action":"text","root":root,"pattern":"marker","mode":"compact"});
        let aliases = BTreeSet::new();
        assert_eq!(
            open_live_profile(&f.location)
                .unwrap()
                .prepare_search(
                    args.as_object().unwrap(),
                    PRINCIPAL,
                    &aliases,
                    false,
                    || Ok(())
                )
                .err(),
            Some("AUTHORIZATION_DENIED")
        );
        let ready = || {
            let prepared = open_live_profile(&f.location)
                .unwrap()
                .with_local_admin_read()
                .prepare_search(
                    args.as_object().unwrap(),
                    PRINCIPAL,
                    &aliases,
                    false,
                    || Ok(()),
                )
                .unwrap();
            let InstalledAction::Ready(action) = prepared else {
                panic!("expected Ready")
            };
            action
        };
        let first = ready();
        assert_eq!(first.scope.workspace_alias, "@filesystem");
        let body = (first.execute)(REQUEST, &mut || Ok(())).unwrap();
        assert_eq!(body["workspace"], "@filesystem");
        assert_eq!(body["matches"][0]["path"], "other.txt");
        let stale = ready();
        fs::rename(&root, root.with_extension("moved")).unwrap();
        fs::create_dir(&root).unwrap();
        fs::write(root.join("new.txt"), "marker replacement").unwrap();
        let mut started = false;
        assert!(
            (stale.execute)(REQUEST, &mut || {
                started = true;
                Ok(())
            })
            .is_err()
        );
        assert!(!started);
    }

    #[test]
    fn search_budget_must_succeed_after_admission_before_the_effect_or_dialect() {
        let f = Fixture::new();
        let args = json!({"workspace":"repo","pattern":"["});
        let prepare = |bound_process| {
            let action = open_live_profile(&f.location)
                .unwrap()
                .prepare_search(
                    args.as_object().unwrap(),
                    PRINCIPAL,
                    &BTreeSet::from(["repo".into()]),
                    false,
                    bound_process,
                )
                .unwrap();
            let InstalledAction::Ready(action) = action else {
                panic!("expected Ready")
            };
            action
        };
        let refused = prepare(|| Err("NATIVE_SEARCH_BUDGET_UNAVAILABLE"));
        assert_eq!(
            (refused.execute)(REQUEST, &mut || panic!("unbounded Search started")),
            Err("NATIVE_SEARCH_BUDGET_UNAVAILABLE")
        );
        let bounded = prepare(|| Ok(()));
        let mut started = false;
        let body = (bounded.execute)(REQUEST, &mut || {
            started = true;
            Ok(())
        })
        .unwrap();
        assert!(started);
        assert_eq!(body["ok"], false);
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .starts_with("Invalid search pattern:")
        );
        assert!(body.get("matches").is_none());
    }

    #[test]
    fn rejects_non_text_and_malformed_inputs_before_any_settlement_or_go() {
        let f = Fixture::new();
        for args in [
            json!({"workspace":"repo","action":"semantic","query":"marker"}),
            json!({"workspace":"repo","queries":["marker"]}),
            json!({"workspace":"repo","action":"text","queries":["marker",""]}),
            json!({"workspace":"repo","pattern":"marker","outputRef":"extraneous"}),
            json!({"workspace":"repo","pattern":"marker","_workflowContext":{}}),
        ] {
            assert_eq!(
                open_live_profile(&f.location)
                    .unwrap()
                    .prepare_search(
                        args.as_object().unwrap(),
                        PRINCIPAL,
                        &BTreeSet::from(["repo".into()]),
                        false,
                        || Ok(()),
                    )
                    .err(),
                Some("INVALID_TOOL_ARGUMENTS"),
                "{args:?}"
            );
        }
    }
}
