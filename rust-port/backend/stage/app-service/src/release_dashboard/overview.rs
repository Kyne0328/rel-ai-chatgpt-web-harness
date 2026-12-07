//! Cold Overview for the normal, owner-authorized Dashboard service.
//! Config is already loaded by the trusted launcher. This route neither opens
//! a user-selected path nor starts a connection, process or import.
use super::build_identity::{LocalBuild, PRODUCT_VERSION};
use super::health::LocalHealth;
#[path = "overview_clock.rs"]
mod clock;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use relai_rust::dashboard_history::DashboardHistory;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        RwLock,
        atomic::{AtomicU64, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

pub(super) enum WorkspaceMetadataProjection {
    Unverified,
    AlreadyCurrent,
    Changed,
}

pub(super) struct WorkspaceProbe {
    resolved: Option<PathBuf>,
    path_exists: bool,
    is_git: bool,
    branch: Option<String>,
}

impl WorkspaceProbe {
    pub(super) fn folder_available(&self) -> bool {
        self.resolved.is_some()
    }

    /// Already-observed fields that affect the snapshot's health row and
    /// findings, outside the workspace.updated reducer's operational slice.
    pub(super) fn same_health_status(&self, other: &Self) -> bool {
        self.folder_available() == other.folder_available()
            && self.path_exists == other.path_exists
    }

    pub(super) fn same_availability(&self, other: &Self) -> bool {
        self.resolved.is_some() == other.resolved.is_some()
            && self.is_git == other.is_git
            && self.branch == other.branch
    }

    pub(super) fn operational(&self) -> Value {
        let mutation = self.resolved.is_none().then(|| json!({
            "blocked":true,"code":"WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE",
            "blockedAt":null,"terminationCertainty":"unknown","recoveryRequired":true,
            "source":"persistent_recovery",
            "message":"Process recovery state cannot be verified. Project changes require review before they can resume."
        }));
        json!({
            "exists":self.resolved.is_some(),"isGit":self.is_git,"branch":self.branch,"unborn":false,
            "ahead":0,"behind":0,"dirty":if self.is_git { Value::Null } else { json!(false) },
            "changedFileCount":0,"sessionChangedFileCount":0,"remotes":[],"remoteAvailable":false,
            "mutationBlock":mutation,
        })
    }
}

pub(super) const APPLICATION: relai_frontend::about::Application<'static> =
    relai_frontend::about::Application {
        name: "Rel.AI MCP",
        version: PRODUCT_VERSION,
        developer_name: "Kyne",
        developer_username: "Kyne0328",
        developer_profile_url: "https://github.com/Kyne0328",
        repository_url: "https://github.com/Kyne0328/rel-ai-chatgpt-web-harness",
        license: "Apache-2.0",
    };

/// Select only from the already bounded Dashboard page, not independent History
/// queries. The release orders Project details by lifecycle time, not by the
/// storage update clock used for paging. Keep stable storage order for ties and
/// for admitted records whose legacy time is unsupported or ambiguous.
fn workspace_recent_tasks<'a>(tasks: &'a [Value], alias: &str) -> Vec<&'a Value> {
    let mut rows: Vec<_> = tasks.iter().filter(|row| row["workspace"] == alias).collect();
    if rows.len() > 1 && rows.iter().all(|row| workspace_lifecycle_clock(row).is_some()) {
        rows.sort_by_cached_key(|row| std::cmp::Reverse(workspace_lifecycle_clock(row)));
    }
    rows
}

fn workspace_lifecycle_clock(row: &Value) -> Option<i64> {
    for key in ["endedAt", "completedAt", "ts", "startedAt"] {
        let Some(value) = row.get(key).filter(|value| !value.is_null()) else { continue; };
        let value = value.as_str()?;
        if value.is_empty() {
            continue;
        }
        return clock::iso_millis(value);
    }
    // No lifecycle time is the release's zero timestamp; do not substitute
    // the persistence stamp.
    Some(0)
}

/// Order existing Dashboard findings like the released health view for
/// ordinary lowercase project names with at most one terminal decimal
/// number. Retain the previous order for ambiguous or mixed legacy labels.
fn sort_project_health_findings(findings: &mut [Value]) {
    use std::cmp::Ordering;

    fn workspace(row: &Value) -> &str {
        row["workspace"].as_str().unwrap_or_default()
    }
    fn code(row: &Value) -> &str {
        row["code"].as_str().unwrap_or_default()
    }
    fn admitted(label: &str) -> bool {
        if label.is_empty() {
            return true;
        }
        let b = label.as_bytes();
        if b.len() > 80 || !b[0].is_ascii_lowercase() {
            return false;
        }
        let i = b.iter().position(u8::is_ascii_digit).unwrap_or(b.len());
        let (prefix, decimal) = b.split_at(i);
        prefix.iter().all(|c| c.is_ascii_lowercase() || matches!(c, b'_' | b'-' | b'.'))
            && decimal.iter().all(u8::is_ascii_digit)
            && (decimal.len() <= 1 || decimal[0] != b'0')
    }
    fn ascii_rank(b: u8) -> u8 {
        match b {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            other => other,
        }
    }
    fn numeric_workspace(left: &str, right: &str) -> Ordering {
        let (a, b) = (left.as_bytes(), right.as_bytes());
        for (i, (&l, &r)) in a.iter().zip(b).enumerate() {
            if l.is_ascii_digit() && r.is_ascii_digit() {
                // The admitted suffix is entirely decimal without leading
                // zeroes. Compare its digit count without integer overflow.
                return (a.len() - i)
                    .cmp(&(b.len() - i))
                    .then_with(|| a[i..].cmp(&b[i..]));
            }
            let order = ascii_rank(l).cmp(&ascii_rank(r));
            if order != Ordering::Equal {
                return order;
            }
        }
        a.len().cmp(&b.len())
    }

    let numeric = findings.iter().all(|v| admitted(workspace(v)));
    findings.sort_by(|a, b| {
        (a["severity"] != "error")
            .cmp(&(b["severity"] != "error"))
            .then_with(|| {
                if numeric {
                    numeric_workspace(workspace(a), workspace(b))
                } else {
                    workspace(a).to_ascii_lowercase().cmp(&workspace(b).to_ascii_lowercase())
                }
            })
            .then_with(|| code(a).cmp(code(b)))
    });
}

fn application_metadata() -> Value {
    let a = APPLICATION;
    json!({"name":a.name,"version":a.version,"developer":{
        "name":a.developer_name,"username":a.developer_username,"profileUrl":a.developer_profile_url},
        "repositoryUrl":a.repository_url,"license":a.license})
}

pub(super) struct Overview {
    config: RwLock<Value>,
    config_path: PathBuf,
    state_dir: PathBuf,
    stream_id: String,
    local_health: LocalHealth,
    tools: &'static [&'static str],
    installed_presentation: u8,
    sealed_cold_history: bool,
    #[cfg(target_os = "linux")]
    local_read_evidence: Option<relai_rust::http::LocalReadEvidence>,
    sequence: AtomicU64,
    #[cfg(target_os = "linux")]
    setup_status_directory: Option<relai_rust::normal_config::SetupStatusDirectory>,
    #[cfg(target_os="linux")]
    owned_setup: Option<std::sync::Arc<super::owned_setup::Store>>,
    #[cfg(target_os="linux")]
    owned_setup_scope: bool,
}

impl Overview {
    pub(super) fn new(
        config: Value,
        config_path: PathBuf,
        state_dir: PathBuf,
        stream_id: String,
        port: u16,
        tools: &'static [&'static str],
        installed_presentation: u8,
        #[cfg(target_os = "linux")] setup_status_directory: Option<
            relai_rust::normal_config::SetupStatusDirectory,
        >,
    ) -> Self {
        Self {
            config: RwLock::new(config),
            config_path,
            state_dir,
            stream_id,
            local_health: LocalHealth::new(port, None),
            tools,
            installed_presentation,
            sealed_cold_history: false,
            #[cfg(target_os = "linux")]
            local_read_evidence: None,
            sequence: AtomicU64::new(0),
            #[cfg(target_os = "linux")]
            setup_status_directory,
            #[cfg(target_os="linux")]
            owned_setup: None,
            #[cfg(target_os="linux")]
            owned_setup_scope: false,
        }
    }

    #[cfg(target_os="linux")]
    pub(super) fn with_owned_setup(mut self, setup:Option<std::sync::Arc<super::owned_setup::Store>>, scope:bool) -> Self{
        self.owned_setup=setup;
        self.owned_setup_scope=scope;
        self
    }

    #[cfg(target_os = "linux")]
    pub(super) fn with_local_read(mut self, evidence: Option<relai_rust::http::LocalReadEvidence>) -> Self {
        self.local_read_evidence = evidence;
        self
    }

    pub(super) fn local_read_verified(&self) -> Option<bool> {
        #[cfg(target_os = "linux")]
        { self.local_read_evidence.as_ref().map(|e| e.observed()) }
        #[cfg(not(target_os = "linux"))]
        { None }
    }

    // The listener is admitted at startup, before serving requests. A bearer
    // discovery listener with zero approved tools is not a stopped listener.
    pub(super) fn with_local_transport(mut self, local_health: LocalHealth) -> Self {
        self.local_health = local_health;
        self
    }

    pub(super) fn public_connection_view(&self, evidence: Option<bool>) -> Value {
        let mut view = self.local_health.connection_summary(Some(&self.state_dir));
        if self.local_health.mounted() {
            // Keep the released dashboard's compact presentation. The direct
            // endpoint retains its descriptive placeholder, never a token.
            view["authHeader"] = json!("configured");
        }
        if let Some(verified) = evidence {
            view["localReadVerified"] = json!(verified);
        }
        view
    }

    // Compare only the exact source spellings already available in this
    // Dashboard snapshot. Nothing in the advisory request grants a path.
    #[cfg(target_os = "linux")]
    pub(super) fn has_configured_project_source(&self, path: &str) -> bool {
        let Ok(config) = self.config.read() else { return false };
        config["workspaces"].as_object().is_some_and(|projects| {
            projects.values().any(|project| {
                project["path"].as_str() == Some(path)
                    || project["sourcePaths"].as_array().is_some_and(|sources| {
                        sources.iter().any(|source| source.as_str() == Some(path))
                    })
            })
        })
    }

    // Filesystem facts needed for Overview and live Events. A validated
    // conventional repo may provide its fixed HEAD label, not a Git operation.
    // Never read worktree files, configuration, index or referenced objects.
    pub(super) fn probe_workspace_states(&self) -> BTreeMap<String, WorkspaceProbe> {
        let Ok(config) = self.config.read() else {
            return BTreeMap::new();
        };
        // Bound additional descriptor/HEAD observations per sample; beyond
        // this budget the original unavailable branch state applies.
        let mut remaining_heads = 32_u8;
        config["workspaces"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(alias, project)| {
                let path = Path::new(project["path"].as_str().unwrap_or_default());
                let resolved = path.canonicalize().ok().filter(|p| p.is_dir());
                let is_git = resolved.is_some() && path.join(".git").exists();
                let branch = if is_git && remaining_heads != 0 {
                    remaining_heads -= 1;
                    // Pass the configured spelling, not the canonicalized
                    // target: an aliased/symlink root must remain unverified.
                    #[cfg(target_os = "linux")]
                    { relai_git_system_probe::worktree::display_branch(path) }
                    #[cfg(not(target_os = "linux"))]
                    { None }
                } else {
                    None
                };
                let path_exists = resolved.is_some() || path.exists();
                (
                    alias.clone(),
                    WorkspaceProbe {
                        resolved,
                        path_exists,
                        is_git,
                        branch,
                    },
                )
            })
            .collect()
    }

    // The caller holds the Events state lock and has already committed.
    // Match an existing exact alias/root; never adopt a new or moved row.
    pub(super) fn apply_workspace_metadata(
        &self,
        metadata: &relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceMetadata,
    ) -> WorkspaceMetadataProjection {
        use WorkspaceMetadataProjection::*;
        let Ok(mut config) = self.config.write() else {
            return Unverified;
        };
        let Some(project) = config["workspaces"]
            .as_object_mut()
            .and_then(|projects| projects.get_mut(&metadata.alias))
        else {
            return Unverified;
        };
        if project["path"] != metadata.path {
            return Unverified;
        }
        let paths = json!(metadata.source_paths);
        if project["sourcePaths"] == paths {
            return AlreadyCurrent;
        }
        project["sourcePaths"] = paths;
        Changed
    }

    /// Install only the new exact normalized row after real native commit.
    /// Existing configured projects and capabilities are never overwritten.
    #[cfg(target_os = "linux")]
    pub(super) fn apply_created_workspace(
        &self,
        saved: &relai_rust::normal_config::dashboard_workspace::DashboardWorkspaceSaved,
    ) -> bool {
        let row = saved.committed_row();
        let metadata = saved.workspace();
        if row["path"].as_str() != Some(&metadata.path)
            || row["sourcePaths"] != json!(metadata.source_paths) {
            return false;
        }
        let Ok(mut config) = self.config.write() else {return false;};
        let Some(workspaces) = config["workspaces"].as_object_mut() else {return false;};
        if workspaces.contains_key(&metadata.alias) {return false;}
        workspaces.insert(metadata.alias.clone(), row.clone());
        true
    }

    // Direct setup reads must not sample workspaces, task history, or the event stream.
    #[cfg(target_os = "linux")]
    pub(super) fn setup_status(&self) -> Option<Value> {
        let config = self.config.read().ok()?;
        self.setup_status_from(&config)
    }

    #[cfg(target_os = "linux")]
    fn setup_status_from(&self, config: &Value) -> Option<Value> {
        use super::setup_status::{Workspaces, observe};

        if let Some(owner) = &self.owned_setup {
            return owner.view();
        }
        if self.owned_setup_scope {
            return None;
        }
        let fact = match config["workspaces"].as_object() {
            Some(rows) if rows.is_empty() => Workspaces::None,
            Some(_) => Workspaces::Present,
            None => Workspaces::Unknown,
        };
        self.setup_status_directory.as_ref()?
            .read_current(|dir| observe(dir, fact).display_status())
            .map(|status| status.aggregate())
    }

    pub(super) fn with_sealed_cold_history(mut self, eligible: bool) -> Self {
        self.sealed_cold_history = eligible;
        self
    }

    pub(super) fn snapshot(
        &self,
        history: Option<&DashboardHistory>,
        query: Option<&str>,
        probes: &BTreeMap<String, WorkspaceProbe>,
        evidence: Option<bool>,
    ) -> Value {
        let Ok(config) = self.config.read() else {
            return json!({"ok":false,"error":"Dashboard workspace metadata unavailable."});
        };
        let now = utc_now();
        let build = LocalBuild::current();
        let tools = self.tools;
        let local_mcp = self.local_health.mounted();
        let limit = query
            .filter(|q| q.len() <= 16384)
            .and_then(|q| url::form_urlencoded::parse(q.as_bytes()).find(|(k, _)| k == "limit"))
            .and_then(|(_, v)| v.trim().parse::<f64>().ok())
            .filter(|v| !v.is_nan() && *v != 0.0)
            .map_or(100, |v| (v.floor() as usize).clamp(1, 500));
        let mut findings = Vec::new();
        let (mut tasks, history_available) = match history {
            Some(history) if self.sealed_cold_history => match history.cold_overview_tasks(limit) {
                Ok(body) => (body["tasks"].as_array().cloned().unwrap_or_default(), true),
                Err(_) => (vec![], false),
            },
            Some(history) => match history
                .get("/api/tasks/history", Some(&format!("limit={limit}")))
            {
                Some((200, body)) => (body["tasks"].as_array().cloned().unwrap_or_default(), true),
                _ => (vec![], false),
            },
            None => (vec![], false),
        };
        if !history_available
            && (history.is_some() || self.state_dir.join("durable-state.sqlite").exists())
        {
            findings.push(json!({"severity":"warning","code":"history_unavailable",
                "message":"The persisted Dashboard history is not available in this service."}));
        }

        let mut config_projects = Vec::new();
        let mut health_projects = Vec::new();
        let mut workspace_states = serde_json::Map::new();
        let workspaces = config["workspaces"].as_object().into_iter().flatten();
        for (alias, project) in workspaces {
            let path = project["path"].as_str().unwrap_or_default();
            let Some(probe) = probes.get(alias) else {
                return json!({"ok":false,"error":"Dashboard workspace metadata unavailable."});
            };
            let exists = probe.resolved.is_some();
            let recent = workspace_recent_tasks(&tasks, alias);
            let last = recent.first().copied().cloned();
            let validation = recent
                .iter()
                .find(|v| v["validation"] != "not_run")
                .map(|v| {
                    let mut validation = serde_json::Map::new();
                    for (from, to) in [("validation", "status"), ("completedAt", "completedAt")] {
                        if let Some(value) = v.get(from) {
                            validation.insert(to.into(), value.clone());
                        }
                    }
                    Value::Object(validation)
                });
            let missing_message = if probe.path_exists {
                format!("Workspace '{alias}' path is not a directory: {path}")
            } else {
                format!("Workspace '{alias}' path does not exist: {path}")
            };
            let mut operational = probe.operational();
            if !exists {
                let mutation = &operational["mutationBlock"];
                findings.push(
                    json!({"severity":"error","code":"workspace_mutation_blocked","workspace":alias,
                    "message":mutation["message"],"mutationBlock":mutation}),
                );
                findings.push(
                    json!({"severity":"error","code":"workspace_unavailable","workspace":alias,
                    "message":missing_message}),
                );
            }
            operational["currentActivity"] = Value::Null;
            operational["lastTask"] = last.unwrap_or(Value::Null);
            operational["lastValidation"] = validation.unwrap_or(Value::Null);
            workspace_states.insert(alias.clone(), operational.clone());
            let mut instructions = json!({"configured":false,"sources":[],"truncated":false,
                "totalBytes":0,"returnedBytes":0,"rejectedSources":[]});
            if !exists && !probe.path_exists {
                instructions["error"] =
                    json!(format!("ENOENT: no such file or directory, lstat '{path}'"));
            }
            let context = project["context"].clone();
            config_projects.push(json!({
                "alias":alias,"path":path,"sourcePaths":project["sourcePaths"],"repoSlug":project["repoSlug"],
                "context":context,"discoveredCommands":{},"validationCommands":[],
                "projectInstructions":instructions,"discoveredTestCommandKeys":[],
                "sessionPolicy":{"trusted":true,"sessionActive":false,"sessionCreatedAt":null,"taskId":null,
                "taskHint":null,"baselineDirty":[],"baselineCaptured":false,"baselineCaptureError":null,"ambiguous":false,
                "activeTaskCount":0,"source":"default"},
                "caution":{"count":0,"recent":[]},"operational":operational,
            }));
            health_projects.push(match &probe.resolved {
                Some(real)=>json!({"alias":alias,"ok":true,"path":real,"context":context,"mutationBlock":null}),
                None=>json!({"alias":alias,"ok":false,"error":missing_message}),
            });
        }
        sort_project_cards(&mut config_projects);
        health_projects.sort_by_key(|v| v["alias"].as_str().unwrap_or_default().to_ascii_lowercase());

        let audit = config["auditLogPath"]
            .as_str()
            .map(PathBuf::from)
            .unwrap_or_else(|| self.state_dir.join("audit.jsonl"));
        let audit_present =
            audit.is_file() || PathBuf::from(format!("{}.1", audit.display())).is_file();
        if audit_present {
            findings.push(json!({"severity":"warning","code":"audit_unavailable",
                "message":"Persisted audit entries are not projected by this service."}));
        }
        sort_project_health_findings(&mut findings);
        let product = project_config(
            &config,
            "productUx",
            &[
                ("staleHours", json!(24)),
                ("enableStateExport", json!(true)),
            ],
        );
        let knowledge = project_config(&config, "knowledge", &[("maxBootstrapBytes", json!(4096))]);
        let access = project_config(
            &config,
            "projectAccess",
            &[("directFilesystem", json!(false))],
        );
        let release = project_config(
            &config,
            "release",
            &[
                ("minimumReadinessScore", json!(80)),
                ("requireHttpToken", json!(true)),
            ],
        );
        let computer = project_config(&config, "computerControl", &[("enabled", json!(false))]);
        let config_view = json!({
            "configPath":self.config_path,"stateDir":self.state_dir,"auditLogPath":audit,
            "localRepoBridge":{"mode":"trusted","visibleTools":tools,"writeAccess":false,
                "verificationAccess":false,"restoreAccess":false},
            "productUx":product,"knowledge":knowledge,"computerControl":computer,"projectAccess":access,
            "release":release,"telemetry":telemetry(&config),"workspaces":config_projects,
        });
        let health = json!({
            "ok":!findings.iter().any(|v|v["severity"]=="error"),"generatedAt":now,
            "staleHours":product["staleHours"],"stateDir":self.state_dir,"workspaces":health_projects,
            "counts":{"workspaces":config_projects.len(),"findings":findings.len()},"findings":findings,
        });
        let public_connection = self.public_connection_view(evidence);
        #[cfg(target_os = "linux")]
        let onboarding = self.setup_status_from(&config);
        let revision_basis = json!([
            config_view,
            workspace_states,
            &tasks,
            audit_present,
            history_available,
            local_mcp,
            build.display_id()
        ]);
        #[cfg(target_os = "linux")]
        let revision_basis = {
            let mut basis = revision_basis;
            basis
                .as_array_mut()
                .expect("fixed revision basis")
                .push(json!(&onboarding));
            basis
        };
        let mut revision_basis = revision_basis;
        if let Some(verified) = evidence {
            revision_basis
                .as_array_mut()
                .expect("fixed revision basis")
                .push(json!({"localReadVerified":verified}));
        }
        let revision = URL_SAFE_NO_PAD.encode(Sha256::digest(revision_basis.to_string()));
        // Only annotate the final V10 rows from the successful owner-closed reader.
        // Workspace copies, revisions, the SSE live view and History APIs retain their old shape.
        if history_available
            && self.installed_presentation & super::HOME_LATEST_TASKS_PRESENTATION != 0
        {
            super::home_latest_tasks::attach_from_closed_history(&mut tasks);
        }
        let mut snapshot = json!({
            "ok":true,"generatedAt":now,"config":config_view,"toolCount":tools.len(),"tools":tools,
            "counts":{"auditEntries":0,"workspaces":config_projects.len()},"health":health,
            "auditTail":{"path":audit,"entries":[],"persistence":{"healthy":!audit_present,"pending":0,
                "retryCount":0,"droppedEntries":0,"lastError":if audit_present {"Audit projection unavailable."}else{""},
                "lastFailureAt":null}},
            "application":application_metadata(),
            "runtime":{"source":"runtime","applicationVersion":PRODUCT_VERSION,"packageVersion":env!("CARGO_PKG_VERSION"),
                "protocolVersion":"2026-07-28","schemaVersion":config["version"],"toolCount":tools.len(),
                "buildIdentity":build.runtime()},
            "repositoryRuntime":null,"runtimeCompatibility":{"available":false,"status":"repository_unavailable",
                "metadataMatches":null,"releaseMetadataMatches":null,
                "sourceParity":{"status":"unknown","verified":false},"restartRequired":false,
                "schemaSensitiveOperationsBlocked":false,"advisoryOnly":true,"activeTaskCount":0,
                "activeTasksPreventRestart":false,"message":"Repository runtime compatibility was not verified."},
            "readiness":{"ok":false,"score":null,"minimumReadinessScore":release["minimumReadinessScore"],
                "meetsMinimum":false,"rating":"unavailable","generatedAt":now,"config":config_view,
                "findings":[{"severity":"warning","code":"readiness_unavailable",
                "message":"MCP and remote connection readiness have not been verified by this service."}],"nextActions":[]},

            "connection":public_connection,"connectionState":{"localService":{"status":if local_mcp{"running"}else{"stopped"}},
                "publicEndpoint":{"status":"disabled","retryAttempt":0,"nextRetryAt":null},
                "chatgptReadiness":{"status":"unavailable"},"dashboardUpdates":{"status":"offline"},"error":null},
            "mcpConnection":self.local_health.mcp_connection(&now),
            "mcpAuthentication":self.local_health.mcp_authentication(),
            "desktopStatus":null,
            "taskActivity":{"state":"idle","activeCalls":0,"activeTaskCount":0,"tasks":[],"taskId":"",
                "workspace":"","tool":"","startedAt":null,"lastTask":null},
            "snapshot":{"streamId":self.stream_id,"sequence":self.sequence.fetch_add(1,Ordering::Relaxed)+1,
                "revision":revision,"generatedAt":now,"modelVersion":4},
            // These arrays are release-shape placeholders, not an owner-verified empty roster.
            // The ordinary service has no managed-process or foreground-operation roster.
            "processRoster":{"status":"unavailable","reason":"owner_not_connected"},
            "tasks":tasks,"workspaceStates":workspace_states,"managedProcesses":[],"commandOperations":[],
        });
        #[cfg(not(target_os = "linux"))]
        let onboarding = Some(json!({
            "completed":!config_projects.is_empty(),"skipped":false,"migrated":false,
            "source":"","handoffPending":false,"needsOnboarding":config_projects.is_empty()
        }));
        if let Some(value) = onboarding {
            snapshot["onboarding"] = value;
        }
        // Only the final passive V10 project rows. Reused readiness, revisions,
        // other workspace copies and SSE never contain this presentation.
        if history_available
            && self.installed_presentation & super::PROJECT_LAST_CHECKS_PRESENTATION != 0
            && let Some(projects) = snapshot["config"]["workspaces"].as_array_mut()
        {
            for project in projects {
                if let Some(last) = project
                    .get_mut("operational")
                    .and_then(|operational| operational.get_mut("lastValidation"))
                {
                    super::project_last_checks::attach_to_closed_last_validation(last);
                }
            }
        }
        snapshot
    }
}

/// The released Projects list consumes config.workspaces in server order,
/// apart from the frontend's selected-first move. Pin the released en-US
/// ordering on the Dashboard's ordinary ASCII alias alphabet; do not guess
/// collation for old CLI aliases beyond that alphabet.
fn sort_project_cards(projects: &mut [Value]) {
    fn alias(card: &Value) -> &str {
        card["alias"].as_str().unwrap_or_default()
    }
    fn ordinary(byte: u8) -> bool {
        byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
    }
    fn primary(byte: u8) -> u8 {
        match byte {
            b'_' => 0,
            b'-' => 1,
            b'.' => 2,
            other => other.to_ascii_lowercase(),
        }
    }
    if projects.iter().all(|card| {
        let name = alias(card);
        (1..=80).contains(&name.len()) && name.bytes().all(ordinary)
    }) {
        projects.sort_by(|a, b| {
            let (a, b) = (alias(a), alias(b));
            a.bytes().map(primary).cmp(b.bytes().map(primary)).then_with(|| {
                a.bytes().map(|v| v.is_ascii_uppercase())
                    .cmp(b.bytes().map(|v| v.is_ascii_uppercase()))
            })
        });
    } else {
        // Preserve the previous stable total order for a mixed legacy list.
        projects.sort_by_key(|card| alias(card).to_ascii_lowercase());
    }
}

fn project_config(config: &Value, key: &str, known: &[(&str, Value)]) -> Value {
    Value::Object(
        known
            .iter()
            .map(|(name, fallback)| {
                (
                    name.to_string(),
                    config[key]
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| fallback.clone()),
                )
            })
            .collect(),
    )
}
fn telemetry(config: &Value) -> Value {
    json!({
        "enabled":false,"diagnosticsEnabled":false,"usageReportingEnabled":false,"initialized":false,
        "usageInitialized":false,"exporter":"","endpointConfigured":config["telemetry"]["endpoint"]
            .as_str().is_some_and(|x|!x.is_empty()),"endpoint":"",
        "sampleRatio":config["telemetry"]["sampleRatio"].as_f64().unwrap_or(1.0),
        "usageLastAttemptAt":"","usageLastSuccessAt":"","usageLastFailureAt":"",
        "diagnosticsLastAttemptAt":"","diagnosticsLastSuccessAt":"","diagnosticsLastFailureAt":"",
        "diagnosticsPendingFailureReports":0,"diagnosticsFailureStorageDrops":0,
        "diagnosticsBatchesAttempted":0,"diagnosticsBatchesDelivered":0,"diagnosticsBatchesFailed":0,
        "diagnosticsReplayedFailureReports":0,
    })
}
pub(super) fn utc_now() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let Ok(seconds) = libc::time_t::try_from(now.as_secs()) else {
        return String::new();
    };
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: both pointers are valid; gmtime_r writes tm if it succeeds.
    if unsafe { libc::gmtime_r(&seconds, tm.as_mut_ptr()) }.is_null() {
        return String::new();
    }
    let tm = unsafe { tm.assume_init() };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        now.subsec_millis()
    )
}
