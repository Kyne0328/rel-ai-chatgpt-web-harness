//! Passive managed-process inventory only. The normal HTTP list owner, not
//! the all-principals dashboard or an OS process scan, authorizes membership.
//! Never send process metadata or a control handle into the WebView.
use super::{
    Checked, Invalid, Owner, Route, ServiceSupervisor, Unavailable, read_saved_auth, valid_alias,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::path::Path;

pub(super) const REQUEST_ID: &str = "desktop-running-commands";
const PAGE: usize = 25;

#[derive(Default, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RunningCommands {
    starting: usize,
    running: usize,
    stopping: usize,
    unresolved: usize,
    has_more: bool,
}

impl ServiceSupervisor {
    pub fn running_commands(&mut self, state: &Path, alias: &str) -> Checked<RunningCommands> {
        if !valid_alias(alias) {
            return Err(Invalid);
        }
        let owner = Owner::current(self)?;
        let token = read_saved_auth(state).map_err(|_| Unavailable)?;
        let (_, reply) = owner.exchange(self, Route::RunningCommands(&token, alias))?;
        let counts = project(alias, &reply)?;
        // This inventory is scoped to the principal and service that handled
        // the request, not a replacement that started during the observation.
        if read_saved_auth(state).map_err(|_| Unavailable)? != token {
            return Err(Unavailable);
        }
        owner.check(self)?;
        Ok(counts)
    }
}

pub(super) fn arguments(alias: &str) -> Value {
    json!({"workspace":alias, "action":"list", "independent":true, "activeOnly":true, "limit":PAGE + 1})
}

fn project(alias: &str, reply: &Value) -> Checked<RunningCommands> {
    let result = &reply["result"];
    let body = &result["structuredContent"];
    let rows = body["processes"].as_array().ok_or(Unavailable)?;
    if reply["jsonrpc"] != "2.0"
        || reply["id"] != REQUEST_ID
        || reply.get("error").is_some()
        || result["isError"] != false
        // Synchronous Process List omits the optional result type.
        || result.get("resultType").is_some_and(|v| v != "complete")
        || body["ok"] != true
        || body.get("work_id").is_some()
        || body.get("workspace").is_some_and(|v| v != alias)
        || body.get("action").is_some_and(|v| v != "list")
        || body["count"].as_u64() != Some(rows.len() as u64)
        || rows.len() > PAGE + 1
    {
        return Err(Unavailable);
    }
    let mut status = RunningCommands {
        has_more: rows.len() > PAGE,
        ..Default::default()
    };
    // Validate even the extra row before reporting a partial page. An
    // orphan is unconfirmed cleanup, not proof of a running command.
    for (index, row) in rows.iter().enumerate() {
        if row["workspace"] != alias {
            return Err(Unavailable);
        }
        let count = match row["status"].as_str() {
            Some("starting") => &mut status.starting,
            Some("running") => &mut status.running,
            Some("stopping") => &mut status.stopping,
            Some("orphaned") => &mut status.unresolved,
            _ => return Err(Unavailable),
        };
        if index < PAGE {
            *count += 1;
        }
    }
    Ok(status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_independent_scoped_list_is_requested() {
        let wire = Route::RunningCommands("fixture-token", "A.b-1")
            .encode(1234)
            .unwrap();
        let (headers, payload) = wire.split_once("\r\n\r\n").unwrap();
        assert!(headers.starts_with("POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:1234\r\n"));
        assert!(headers.contains("\r\nAuthorization: Bearer fixture-token\r\n"));
        assert!(headers.contains("\r\nMCP-Name: relai_process\r\n"));
        let request: Value = serde_json::from_str(payload).unwrap();
        assert_eq!(request["method"], "tools/call");
        assert_eq!(request["id"], REQUEST_ID);
        assert_eq!(request["params"]["name"], "relai_process");
        assert_eq!(
            request["params"]["arguments"],
            json!({"workspace":"A.b-1","action":"list","activeOnly":true,"independent":true,"limit":26})
        );
        for bad in [
            "",
            ".",
            "__proto__",
            "@filesystem",
            "abc/xyz",
            "abc\r\nOrigin: private",
        ] {
            assert!(Route::RunningCommands("token", bad).encode(1234).is_err());
        }
        assert!(
            Route::RunningCommands("x\r\nInjected: true", "A")
                .encode(1234)
                .is_err()
        );
    }

    #[test]
    fn counts_only_nonterminal_rows_from_one_project() {
        let row = |status: &str| {
            json!({"workspace":"Demo","status":status,"label":"private",
            "commandSummary":"private","processId":"private","pid":314,"purpose":"private","workSessionId":"private",
            "cwd":"private","error":"private","stdoutTail":"private","environmentKeys":["private"]})
        };
        let response = |rows: Vec<Value>| {
            json!({"jsonrpc":"2.0","id":REQUEST_ID,
            "result":{"isError":false,"resultType":"complete",
                "structuredContent":{"ok":true,"count":rows.len(),"processes":rows}}})
        };
        let reply = response(vec![
            row("starting"),
            row("running"),
            row("stopping"),
            row("orphaned"),
        ]);
        assert_eq!(
            serde_json::to_value(project("Demo", &reply).unwrap()).unwrap(),
            json!({"starting":1,"running":1,"stopping":1,"unresolved":1,"hasMore":false})
        );
        assert_eq!(
            project("Demo", &response(vec![])).unwrap(),
            RunningCommands::default()
        );
        let mut synchronous = reply.clone();
        synchronous["result"]
            .as_object_mut()
            .unwrap()
            .remove("resultType");
        assert_eq!(project("Demo", &synchronous), project("Demo", &reply));
        assert!(project("Other", &reply).is_err());
        for (name, value) in [
            ("work_id", json!("other-work")),
            ("workspace", json!("Other")),
            ("action", json!("status")),
        ] {
            let mut bad = reply.clone();
            bad["result"]["structuredContent"][name] = value;
            assert!(project("Demo", &bad).is_err());
        }
        let mut bad = reply.clone();
        bad["error"] = json!({"message":"private"});
        assert!(project("Demo", &bad).is_err());
        for (pointer, value) in [
            ("/id", json!("desktop-browser-status")),
            ("/result/isError", json!(true)),
            ("/result/resultType", json!("pending")),
            ("/result/resultType", Value::Null),
            ("/result/structuredContent/count", json!(3)),
            (
                "/result/structuredContent/processes/1/status",
                json!("stopped"),
            ),
            (
                "/result/structuredContent/processes/1/workspace",
                json!("Other"),
            ),
        ] {
            let mut bad = reply.clone();
            *bad.pointer_mut(pointer).unwrap() = value;
            assert!(project("Demo", &bad).is_err());
        }
        let mut rows = vec![row("running"); PAGE + 1];
        assert_eq!(
            project("Demo", &response(rows.clone())).unwrap(),
            RunningCommands {
                running: PAGE,
                has_more: true,
                ..Default::default()
            }
        );
        rows[PAGE]["workspace"] = json!("Other");
        assert!(project("Demo", &response(rows)).is_err());
        assert!(project("Demo", &response(vec![row("running"); PAGE + 2])).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "requires the exact Node runtime and source HTTP CLI"]
    fn supervised_cli_excludes_other_principals_and_projects() {
        use crate::desktop_service::{NodeServiceCommand, ServiceLaunchOptions};
        use std::{
            fs, net::TcpListener, os::unix::fs::PermissionsExt, path::PathBuf, process::Command,
        };

        let node = std::env::var_os("RELAI_TEST_NODE").unwrap();
        let repo = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .unwrap();
        let command = NodeServiceCommand::from_trusted_paths(
            &node,
            repo.join("bin/rel-ai-mcp-http.js"),
            &repo,
        )
        .unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let state = root.join("state");
        for dir in ["state", "alpha", "process-other", "empty"] {
            fs::create_dir(root.join(dir)).unwrap();
        }
        let config = state.join("config.json");
        fs::write(
            &config,
            serde_json::to_vec(&json!({"version":7,"stateDir":state,
            "telemetry":{"diagnosticsEnabled":false,"usageReportingEnabled":false,"endpoint":""},
            "workspaces":{"alpha":{"path":root.join("alpha")},"empty":{"path":root.join("empty")},
                "process-other":{"path":root.join("process-other")}}}))
            .unwrap(),
        )
        .unwrap();
        let credentials = state.join(".env");
        let saved = "REL_AI_MCP_TOKEN=running-commands-fixture\n";
        fs::write(&credentials, saved).unwrap();
        fs::set_permissions(&credentials, fs::Permissions::from_mode(0o600)).unwrap();

        // Reuse the inert PID-less roster. No process is started or controlled
        // through MCP. Four same-owner task records, one foreign principal,
        // one other project and one terminal record enter ordinary recovery.
        let fixture = r#"
            import {seedInstalledProcessList} from './test/helpers/installed-process-list.mjs';
            import path from 'node:path';
            await seedInstalledProcessList({
              packageRoot: process.cwd(), sourceReference: true,
              state: process.env.REL_AI_MCP_STATE_DIR, httpWorkspace: 'alpha',
              workspaces: {
                alpha: path.join(process.env.HOME, 'alpha'),
                'process-other': path.join(process.env.HOME, 'process-other')
              }
            });"#;
        let seeded = Command::new(node)
            .current_dir(&repo)
            .env_clear()
            .env("HOME", &root)
            .env("REL_AI_MCP_CONFIG", &config)
            .env("REL_AI_MCP_STATE_DIR", &state)
            .args(["--input-type=module", "-e", fixture])
            .status()
            .unwrap();
        assert!(seeded.success());
        let probe = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = probe.local_addr().unwrap().port();
        drop(probe);
        let mut owner = ServiceSupervisor::start_with_options(
            command,
            &config,
            &state,
            ServiceLaunchOptions { port: Some(port) },
        )
        .unwrap();
        assert_eq!(
            owner.running_commands(&state, "alpha").unwrap(),
            RunningCommands {
                unresolved: 4,
                ..Default::default()
            }
        );
        assert_eq!(
            owner.running_commands(&state, "process-other").unwrap(),
            RunningCommands {
                unresolved: 1,
                ..Default::default()
            }
        );
        assert_eq!(
            owner.running_commands(&state, "empty").unwrap(),
            RunningCommands::default()
        );
        assert!(owner.running_commands(&state, "unknown").is_err());
        fs::write(&credentials, "REL_AI_MCP_TOKEN=wrong\n").unwrap();
        assert!(owner.running_commands(&state, "alpha").is_err());
        fs::write(&credentials, saved).unwrap();
        assert!(owner.stop().clean);
        assert!(owner.running_commands(&state, "alpha").is_err());
    }
}
