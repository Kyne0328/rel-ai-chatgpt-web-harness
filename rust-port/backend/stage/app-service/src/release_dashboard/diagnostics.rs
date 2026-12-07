//! The released Troubleshooting read contract for the currently supported
//! local facts. Configuration is selected by the normal owner launcher; no
//! request path, saved profile, database, log or host metrics are opened.
use super::build_identity::LocalBuild;
use super::health::LocalHealth;
#[cfg(target_os = "linux")]
#[path = "diagnostics_terminal.rs"]
mod diagnostics_terminal;
#[cfg(target_os = "linux")]
use relai_git_system_probe::worktree as diagnostics_worktree;
#[cfg(target_os = "linux")]
static WORKTREE_CHECKS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
use serde_json::{Value, json};
use std::{cmp::Ordering, collections::BTreeMap, fmt::Write as _, path::PathBuf};

#[cfg(target_os = "linux")]
use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
#[cfg(target_os = "linux")]
use tokio::sync::watch;

#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
struct RuntimeObservations {
    terminal: bool,
    git_version: Option<String>,
}

#[cfg(target_os = "linux")]
type RuntimeProbe = Arc<Mutex<Option<CachedRuntimeProbe>>>;

#[cfg(target_os = "linux")]
struct CachedRuntimeProbe {
    started: Instant,
    results: watch::Receiver<Option<Arc<RuntimeObservations>>>,
}

#[cfg(target_os = "linux")]
fn runtime_probe(
    cache: &RuntimeProbe,
) -> Option<watch::Receiver<Option<Arc<RuntimeObservations>>>> {
    let now = Instant::now();
    let mut cache = cache.lock().ok()?;
    if let Some(previous) = cache.as_ref()
        && now.saturating_duration_since(previous.started) < Duration::from_secs(30)
    {
        return Some(previous.results.clone());
    }
    let (sender, results) = watch::channel(None);
    tokio::task::spawn_blocking(move || {
        let result = RuntimeObservations {
            terminal: diagnostics_terminal::probe(),
            git_version: relai_git_system_probe::probe_system_git_version(),
        };
        sender.send_replace(Some(Arc::new(result)));
    });
    *cache = Some(CachedRuntimeProbe {
        started: now,
        results: results.clone(),
    });
    Some(results)
}

pub(super) const MAX_ALIASES: usize = 64;
const MAX_QUERY_BYTES: usize = 1024;
const MUTATION_MESSAGE: &str = "Process recovery state cannot be verified. Project changes require review before they can resume.";
pub(super) const UNCHECKED_MESSAGE: &str =
    "Service logs, failed activity, and host resources were not collected by this report.";

#[derive(Clone, Default)]
pub(super) struct Diagnostics {
    // Only owner-selected canonical startup definitions, never a grant from
    // a request. Workspace source-root edits do not move these project roots.
    workspaces: BTreeMap<String, PathBuf>,
    excluded_aliases: usize,
    #[cfg(target_os = "linux")]
    runtime: RuntimeProbe,
}

impl Diagnostics {
    pub(super) fn new(config: &Value) -> Self {
        let mut model = Self::default();
        for (alias, workspace) in config["workspaces"].as_object().into_iter().flatten() {
            if valid_alias(alias) {
                let path = workspace["path"]
                    .as_str()
                    .map(PathBuf::from)
                    .filter(|p| p.is_absolute())
                    .unwrap_or_default();
                model.workspaces.insert(alias.clone(), path);
            } else {
                model.excluded_aliases += 1;
            }
        }
        model
    }

    #[cfg(target_os = "linux")]
    pub(super) async fn with_runtime_checks(
        &self,
        (status, mut report): (u16, Value),
    ) -> (u16, Value) {
        // Authentication and workspace query validation have already succeeded.
        // Cache one machine-global sample per 30 seconds for the local checks,
        // not one child per HTTP request or configured workspace.
        let selected_path = report["scope"]["workspace"]
            .as_str()
            .filter(|alias| !alias.is_empty())
            .and_then(|alias| self.workspaces.get(alias))
            .cloned();
        let Some(checks) = report.get_mut("checks").and_then(Value::as_array_mut) else {
            return (status, report);
        };
        if status != 200 {
            return (status, report);
        }
        let Some(mut pending) = runtime_probe(&self.runtime) else {
            return (status, report);
        };
        // A dropped client does not cancel and restart the single bounded probe.
        // If the worker stops without proof, keep the original Not run rows.
        let result = loop {
            if let Some(result) = pending.borrow_and_update().clone() {
                break Some(result);
            }
            if pending.changed().await.is_err() {
                break None;
            }
        };
        let Some(result) = result else {
            return (status, report);
        };
        // Only the selected alias from the validated normal report can
        // reach this fixed metadata probe. No request path or arbitrary Git
        // arguments. The probe never enters another repository.
        let worktree = match selected_path.and_then(|path| {
            WORKTREE_CHECKS
                .try_acquire()
                .ok()
                .map(|permit| (path, permit))
        }) {
            Some((path, permit)) => tokio::time::timeout(
                Duration::from_secs(2),
                tokio::task::spawn_blocking(move || {
                    let _permit = permit;
                    diagnostics_worktree::probe(&path)
                }),
            )
            .await
            .ok()
            .and_then(Result::ok),
            None => None,
        };
        for check in checks {
            match check["id"].as_str() {
                Some("terminal-runtime") => {
                    *check = if result.terminal {
                        json!({"id":"terminal-runtime","title":"Terminal runtime","status":"Passed",
                           "detail":"The native runtime opened a local PTY pair."})
                    } else {
                        json!({"id":"terminal-runtime","title":"Terminal runtime","status":"Unavailable",
                           "detail":"The native runtime could not open a local PTY pair."})
                    }
                }
                Some("git-cli") => {
                    *check = match &result.git_version {
                        Some(version) => {
                            json!({"id":"git-cli","title":"Git CLI","status":"Passed","detail":version})
                        }
                        None => json!({"id":"git-cli","title":"Git CLI","status":"Unavailable",
                                  "detail":"The local Git version check could not be completed."}),
                    }
                }
                Some("git-workspace") => {
                    if let Some(verified) = worktree {
                        *check = json!({
                            "id":"git-workspace","title":"Selected project Git working tree",
                            "status":if verified {"Passed"} else {"Unavailable"},
                            "detail":if verified {
                                "Rel.AI verified a standard local Git working-tree layout."
                            } else {
                                "The selected project could not be verified as a standard local Git working tree."
                            }
                        });
                    }
                }
                _ => {}
            }
        }
        (status, report)
    }

    pub(super) fn get(
        &self,
        health: LocalHealth,
        query: Option<&str>,
        generated_at: &str,
        observed: impl FnOnce(&str) -> BTreeMap<String, bool>,
    ) -> (u16, Value) {
        let Ok(alias) = workspace_query(query) else {
            return error(
                400,
                "request_invalid",
                "Request could not be read",
                "The diagnostics workspace selection is invalid.",
                "Check the submitted values and try again.",
                "Review the form",
                "",
            );
        };
        let selected = !alias.is_empty();
        // Future or newly created aliases are display-only. Existing checks
        // stay within the startup registry, even after a native creation.
        let live = if selected && self.workspaces.contains_key(&alias) {
            BTreeMap::new()
        } else {
            observed(&alias)
        };
        let additions = live.iter().filter(|(name, _)| {
            !self.workspaces.contains_key(*name) && (!selected || **name == alias)
        });
        if selected && !self.workspaces.contains_key(&alias) && !live.contains_key(&alias) {
            return error(
                404,
                "workspace_unavailable",
                "Project is unavailable",
                "The diagnostics workspace is not configured.",
                "Fix the project folder or remove the project if you no longer use it.",
                "Open Projects",
                "#workspaces",
            );
        }
        if !selected && self.workspaces.len() + additions.clone().count() > MAX_ALIASES {
            return error(
                409,
                "diagnostics_unavailable",
                "Troubleshooting info is unavailable",
                "Select a configured project to check diagnostics for a larger workspace list.",
                "Refresh the dashboard. Restart Rel.AI if the troubleshooting page still does not load.",
                "Open Connection",
                "#settings/connection",
            );
        }

        // This ordinary report can only be served by the already-bound
        // local Dashboard. Its optional MCP handler is a separate fact
        // used for the credential finding, not the listener check.
        let mounted = health.mounted();
        let mut findings = Vec::new();
        for (name, path) in self
            .workspaces
            .iter()
            .filter(|(name, _)| !selected || **name == alias)
        {
            // Check one filesystem fact only for the existing startup path.
            let available = path.is_absolute() && path.metadata().is_ok_and(|m| m.is_dir());
            if !available {
                workspace_unavailable(&mut findings, name);
            }
        }
        for (name, available) in additions {
            if !available {
                workspace_unavailable(&mut findings, name);
            }
        }
        if !mounted {
            findings.push(Finding {
                severity: "error",
                code: "configuration_invalid",
                alias: "",
                title: "Connection settings need attention",
                impact: "The private local MCP bearer credential is missing.".into(),
                recommendation: "Open Connection settings, fix the highlighted value, and try again.",
                label: "Open Connection settings",
                href: "#settings/connection".into(),
                details: json!({"staticBearerConfigured":false}),
            });
        }
        findings.push(Finding {
            severity: "warning",
            code: "public_endpoint_failed",
            alias: "",
            title: "ChatGPT connection unavailable",
            impact: "The local dashboard works, but the OpenAI Secure MCP Tunnel is not available for ChatGPT requests.".into(),
            recommendation: "Review the Connection settings for this computer or open Troubleshooting.",
            // A navigation affordance, not the release's unavailable restart provider.
            label: "Open Connection",
            href: "#settings/connection".into(),
            details: json!({"endpointStatus":"disabled"}),
        });
        findings.push(Finding {
            severity: "warning",
            code: "diagnostics_unavailable",
            alias: "",
            title: "Runtime and activity diagnostics were not checked",
            impact: UNCHECKED_MESSAGE.into(),
            recommendation: "Use the available workspace and connection findings to troubleshoot the current setup.",
            label: "Open Connection",
            href: "#settings/connection".into(),
            details: if !selected {
                json!({"scopeLimited":true,"excludedWorkspaceCount":self.excluded_aliases})
            } else {
                json!({"scopeLimited":true})
            },
        });
        findings.sort_by(|a, b| {
            rank(a.severity)
                .cmp(&rank(b.severity))
                .then_with(|| alias_cmp(a.alias, b.alias))
                .then_with(|| a.code.cmp(b.code))
                .then_with(|| a.title.cmp(b.title))
        });
        let blocking = findings
            .iter()
            .filter(|item| item.severity == "error")
            .count();
        let warnings = findings.len() - blocking;
        let build = LocalBuild::current();
        let report_text = report_text(generated_at, &alias, blocking, warnings, &findings, build);
        let mut checks = vec![
            not_run(
                "terminal-runtime",
                "Terminal runtime",
                "Native terminal runtime was not checked.",
            ),
            not_run("git-cli", "Git CLI", "A Git command was not run."),
        ];
        if !alias.is_empty() {
            checks.push(not_run(
                "git-workspace",
                "Selected project Git working tree",
                "The Git working tree was not checked.",
            ));
        }
        (
            200,
            json!({
                "ok":true,
                "generatedAt":generated_at,
                "scope":{"workspace":alias},
                "application":build.diagnostic_application(),
                "summary":{
                    "blocking":blocking,"warnings":warnings,"recommendations":0,"total":findings.len(),
                },
                "findings":findings.iter().map(Finding::json).collect::<Vec<_>>(),
                "connectionState":{
                    "localService":{"status":"running"},
                    "publicEndpoint":{"status":"disabled"},
                },
                "checks":checks,
                "tunnelHealth":null,
                "resourceDiagnostics":null,
                "logs":{
                    "runtime":{
                        "available":false,"persistent":false,
                        "persistence":{"healthy":true,"failureCount":0,"lastFailureAt":null,"lastError":""},
                        "revision":0,"count":0,"entries":[],
                    },
                    "failedActivity":[],
                    "requests":[],
                },
                "reportText":report_text,
            }),
        )
    }
}

struct Finding<'a> {
    severity: &'static str,
    code: &'static str,
    alias: &'a str,
    title: &'static str,
    impact: String,
    recommendation: &'static str,
    label: &'static str,
    href: String,
    details: Value,
}

impl Finding<'_> {
    fn json(&self) -> Value {
        json!({
            "id":format!("{}:{}:",self.code,self.alias),
            "severity":self.severity,"code":self.code,"title":self.title,
            "impact":self.impact,"recommendation":self.recommendation,
            "action":{"label":self.label,"href":self.href},
            "context":[],"details":self.details,
        })
    }
}

pub(super) fn valid_alias(alias: &str) -> bool {
    !alias.is_empty()
        && alias.len() <= 80
        && alias
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

fn workspace_query(query: Option<&str>) -> Result<String, ()> {
    let query = query.unwrap_or_default();
    if query.len() > MAX_QUERY_BYTES {
        return Err(());
    }
    if query.is_empty() {
        return Ok(String::new());
    }
    let mut items = url::form_urlencoded::parse(query.as_bytes());
    let (name, value) = items.next().ok_or(())?;
    let value = value.trim();
    if name != "workspace" || items.next().is_some() || (!value.is_empty() && !valid_alias(value)) {
        return Err(());
    }
    Ok(value.to_owned())
}

fn workspace_unavailable<'a>(findings: &mut Vec<Finding<'a>>, alias: &'a str) {
    let impact = format!("Workspace {alias} may be unavailable or unreliable.");
    let href = format!("#workspaces?workspace={alias}");
    findings.push(Finding {
        severity: "error",
        code: "workspace_mutation_blocked",
        alias,
        title: "Workspace mutation blocked",
        impact: impact.clone(),
        recommendation: MUTATION_MESSAGE,
        label: "Review workspace",
        href: href.clone(),
        details: json!({
            "severity":"error","code":"workspace_mutation_blocked","workspace":alias,
            "message":MUTATION_MESSAGE,
            "mutationBlock":{
                "blocked":true,"code":"WORKSPACE_MUTATION_RECOVERY_UNAVAILABLE","blockedAt":null,
                "terminationCertainty":"unknown","recoveryRequired":true,"source":"persistent_recovery",
                "message":MUTATION_MESSAGE,
            }
        }),
    });
    findings.push(Finding {
        severity: "error",
        code: "workspace_unavailable",
        alias,
        title: "Workspace unavailable",
        impact,
        recommendation: "Fix the project folder or remove the project if you no longer use it.",
        label: "Review workspace",
        href,
        details: json!({"severity":"error","code":"workspace_unavailable","workspace":alias}),
    });
}

fn not_run(id: &str, title: &str, detail: &str) -> Value {
    json!({"id":id,"title":title,"status":"Not run","detail":detail})
}

fn rank(severity: &str) -> u8 {
    match severity {
        "error" => 0,
        "warning" => 1,
        _ => 2,
    }
}

// For the bounded ASCII alias set, sort numeric runs naturally and do not
// order by the case spelling. This matches the released visible aliases
// (e.g. Project2 precedes project10), without system-locale state.
fn alias_cmp(left: &str, right: &str) -> Ordering {
    fn weight(byte: u8) -> u8 {
        match byte {
            b'_' => 1,
            b'-' => 2,
            b'.' => 3,
            _ => byte.to_ascii_lowercase(),
        }
    }
    let (mut a, mut b) = (left.as_bytes(), right.as_bytes());
    while let (Some(x), Some(y)) = (a.first(), b.first()) {
        if x.is_ascii_digit() && y.is_ascii_digit() {
            let ax = a.iter().take_while(|v| v.is_ascii_digit()).count();
            let by = b.iter().take_while(|v| v.is_ascii_digit()).count();
            let x = &a[a[..ax].iter().take_while(|&&v| v == b'0').count()..ax];
            let y = &b[b[..by].iter().take_while(|&&v| v == b'0').count()..by];
            match x.len().cmp(&y.len()).then_with(|| x.cmp(y)) {
                Ordering::Equal => {
                    a = &a[ax..];
                    b = &b[by..];
                }
                order => return order,
            }
        } else {
            match weight(*x).cmp(&weight(*y)) {
                Ordering::Equal => {
                    a = &a[1..];
                    b = &b[1..];
                }
                order => return order,
            }
        }
    }
    a.len().cmp(&b.len())
}

fn report_text(
    generated_at: &str,
    alias: &str,
    blocking: usize,
    warnings: usize,
    findings: &[Finding<'_>],
    build: &LocalBuild,
) -> String {
    let scope = if alias.is_empty() {
        "all workspaces"
    } else {
        alias
    };
    let mut out = format!(
        "Rel.AI MCP diagnostic report\nGenerated: {generated_at}\nScope: {scope}\nFindings: {blocking} blocking, {warnings} warnings, 0 recommendations"
    );
    build.append_diagnostic_text(&mut out);
    for finding in findings {
        let _ = write!(
            out,
            "\n\n[{}] {}\n{}\nImpact: {}\nAction: {}",
            finding.severity.to_ascii_uppercase(),
            finding.code,
            finding.title,
            finding.impact,
            finding.recommendation
        );
    }
    if out.len() > 30_000 {
        out.truncate(out.floor_char_boundary(30_000));
        out.push_str("\n[diagnostic text truncated]");
    }
    out
}

fn error(
    status: u16,
    code: &str,
    title: &str,
    message: &str,
    recovery: &str,
    action: &str,
    href: &str,
) -> (u16, Value) {
    (
        status,
        json!({
            "ok":false,"errorCode":code,"error":message,"title":title,
            "recovery":{"message":recovery,"actionLabel":action,"href":href,"retryable":true},
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diagnostic_listener_status_is_independent_of_mcp_mount() {
        for tools in [None, Some(0)] {
            let health = LocalHealth::new(3333, tools);
            let (status, report) =
                Diagnostics::default().get(health, None, "2026-12-05T00:00:00.000Z", |_| {
                    BTreeMap::new()
                });
            assert_eq!(status, 200);
            assert_eq!(
                report["connectionState"]["localService"]["status"],
                "running"
            );
            assert_eq!(
                report["connectionState"]["publicEndpoint"]["status"],
                "disabled"
            );
            assert!(report["tunnelHealth"].is_null());
            assert_eq!(
                report["findings"].as_array().unwrap().iter().any(|f| {
                    f["code"] == "configuration_invalid"
                        && f["details"]["staticBearerConfigured"] == false
                }),
                tools.is_none()
            );
            assert_eq!(
                health.health()["serverStatus"],
                if tools.is_some() { "ready" } else { "stopped" }
            );
        }
    }
}
