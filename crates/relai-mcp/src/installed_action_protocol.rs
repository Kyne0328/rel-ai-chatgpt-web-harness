//! Fixed, private channel from the existing installed server to the canonical
//! action owner. A wire request can select an action or a resource, never the
//! transport class, configuration, profile, or granted filesystem roots.
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::io::{BufRead, Write};

pub const VERSION: u8 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstalledTransport {
    Stdio,
    AuthenticatedHttp,
    DeveloperLoopbackHttp,
    DashboardWorkStop,
    DashboardWorkCancel,
}

impl InstalledTransport {
    pub fn from_parent_argument(value: &str) -> Option<Self> {
        match value {
            "stdio" => Some(Self::Stdio),
            "authenticated-http" => Some(Self::AuthenticatedHttp),
            "developer-loopback-http" => Some(Self::DeveloperLoopbackHttp),
            _ => None,
        }
    }

    pub fn connector(self) -> bool {
        !matches!(self, Self::Stdio | Self::DashboardWorkStop | Self::DashboardWorkCancel)
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InstalledTool {
    #[serde(rename = "relai_read")]
    Read,
    #[serde(rename = "relai_snapshot")]
    Snapshot,
    #[serde(rename = "relai_search")]
    Search,
    #[serde(rename = "relai_work")]
    Work,
    #[serde(rename = "relai_edit")]
    Edit,
    #[serde(rename = "relai_publish")]
    Publish,
    #[serde(rename = "relai_changes")]
    Changes,
    #[serde(rename = "relai_exec")]
    Exec,
    #[serde(rename = "relai_ui")]
    Ui,
    #[serde(rename = "relai_browser")]
    Browser,
    #[serde(rename = "relai_compose")]
    Compose,
    #[serde(rename = "relai_computer")]
    Computer,
    #[serde(rename = "relai_desktop")]
    Desktop,
    #[serde(rename = "relai_inspect")]
    Inspect,
    #[serde(rename = "relai_validate")]
    Validate,
    #[serde(rename = "relai_process")]
    Process,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "method", deny_unknown_fields)]
pub enum InstalledRequest {
    #[serde(rename = "tools/call")]
    Call {
        tool: InstalledTool,
        arguments: Map<String, Value>,
    },
    #[serde(rename = "resources/read")]
    Resource { uri: String },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Frame {
    version: u8,
    request_id: String,
    principal_fingerprint: String,
    request: InstalledRequest,
    // A private packaged-host observer only. This does not enter dispatch.
    #[serde(default)]
    trace_dispatch: bool,
}

impl Frame {
    fn parse(input: &Value) -> Option<Self> {
        let request: Self = serde_json::from_value(input.clone()).ok()?;
        if request.version != VERSION
            || !uuid(&request.request_id)
            || request.principal_fingerprint.len() != 43
            || !request
                .principal_fingerprint
                .bytes()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'-' | b'_'))
        {
            return None;
        }
        Some(request)
    }
}

pub(crate) fn uuid(value: &str) -> bool {
    value.len() == 36
        && value.bytes().enumerate().all(|(i, byte)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_digit() || matches!(byte, b'a'..=b'f')
            }
        })
}

pub type ActionResult = Result<Value, &'static str>;

#[derive(Debug, Clone, Copy, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkPhase {
    Independent,
    Active,
    Terminal,
    // The generic Work and Process Manager host already holds the turn.
    Host,
}

// Host scheduling sees only the canonical labels already admitted in Rust.
// No raw request selector, chosen file path, or workspace grant is echoed.
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPreparedScope {
    pub workspace_alias: String,
    pub work_id: Option<String>,
    pub work_phase: WorkPhase,
    pub clear_revision: Option<u64>,
}

/// Only a running text Search may ask the existing index/Work producers for
/// ranking metadata. An answer can label already-observed groups by ordinal;
/// it cannot carry a pathname, grant a root, run a query or choose the action.
pub trait EffectChannel {
    fn started(&mut self) -> Result<(), &'static str>;
    #[cfg(target_os = "linux")]
    fn commit_probe(&mut self, _probe: Value) -> ActionResult {
        Err("PUBLISH_COMMIT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn tidy_probe(&mut self, _probe: Value) -> ActionResult {
        Err("TIDY_PLAN_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn diff_probe(&mut self, _probe: Value) -> ActionResult {
        Err("REVIEW_DIFF_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn checkpoint_review(
        &mut self, _alias: &str, _root: &str, _work: Option<&str>, _scope: &str,
    ) -> Result<String, &'static str> {
        Err("REVIEW_CHECKPOINT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn process_roster(&mut self) -> Result<crate::process_list::Roster, &'static str> {
        Err("PROCESS_LIST_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_console(&mut self, _alias: &str, _limit: u16, _clear: bool) -> ActionResult {
        Err("NATIVE_UI_CONSOLE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_network(&mut self, _alias: &str, _limit: u16, _clear: bool) -> ActionResult {
        Err("NATIVE_UI_NETWORK_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_start(&mut self, _alias: &str, _size: [u16; 2], _timeout_ms: u64, _headless: bool) -> ActionResult {
        Err("NATIVE_UI_START_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_interact(&mut self, _alias: &str, _order: ui_stop::InteractionOrder) -> ActionResult {
        Err("NATIVE_UI_INTERACT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_navigate(&mut self, _alias: &str, _timeout_ms: u64) -> ActionResult {
        Err("NATIVE_UI_NAVIGATE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_reload(&mut self, _alias: &str, _timeout_ms: u64) -> ActionResult {
        Err("NATIVE_UI_RELOAD_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_screenshot(&mut self, _alias: &str, _full_page: bool) -> ActionResult {
        Err("NATIVE_UI_SCREENSHOT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_snapshot(&mut self, _alias: &str, _timeout_ms: u64) -> ActionResult {
        Err("NATIVE_UI_SNAPSHOT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_viewport(&mut self, _alias: &str, _size: [u16; 2]) -> ActionResult {
        Err("NATIVE_UI_VIEWPORT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn ui_stop(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_UI_STOP_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_handoff(&mut self, _alias: &str, _order: browser_handoff::Order) -> ActionResult {
        Err("NATIVE_BROWSER_HANDOFF_UNAVAILABLE")
    }

    #[cfg(target_os = "linux")]
    fn browser_open_tab(&mut self, _alias: &str, _destination: browser_open_tab::Destination, _timeout: u64) -> ActionResult {
        Err("NATIVE_BROWSER_OPEN_TAB_UNAVAILABLE")
    }

    #[cfg(target_os = "linux")]
    fn browser_download(&mut self, _alias: &str, _intent: &browser_download::Intent<'_>) -> ActionResult {
        Err("NATIVE_BROWSER_DOWNLOAD_UNAVAILABLE")
    }

    #[cfg(target_os = "linux")]
    fn browser_screenshot(&mut self, _alias: &str, _full_page: bool) -> ActionResult {
        Err("NATIVE_BROWSER_SCREENSHOT_UNAVAILABLE")
    }

    #[cfg(target_os = "linux")]
    fn browser_resume(&mut self, _alias: &str, _turn: browser_resume::Turn) -> ActionResult {
        Err("NATIVE_BROWSER_RESUME_UNAVAILABLE")
    }

    #[cfg(target_os = "linux")]
    fn browser_start(&mut self, _alias: &str, _order: browser_start::Order) -> ActionResult {
        Err("NATIVE_BROWSER_START_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_interact(&mut self, _alias: &str, _order: browser_interact::Order) -> ActionResult {
        Err("NATIVE_BROWSER_INTERACT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_status(&mut self, _alias: &str, _action: &str, _detail: bool) -> ActionResult {
        Err("NATIVE_BROWSER_STATUS_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_stop(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_BROWSER_STOP_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_close_tab(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_BROWSER_CLOSE_TAB_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_navigate(&mut self, _alias: &str, _timeout: u64) -> ActionResult {
        Err("NATIVE_BROWSER_NAVIGATE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_snapshot(&mut self, _alias: &str, _detail: &str, _timeout: u64) -> ActionResult {
        Err("NATIVE_BROWSER_SNAPSHOT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn browser_upload(&mut self, _file: &std::fs::Metadata, _timeout: u64) -> Result<(), &'static str> {
        Err("NATIVE_BROWSER_UPLOAD_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn compose(&mut self, _timeout: u64, _has_owner: bool) -> ActionResult {
        Err("NATIVE_COMPOSE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn computer_status(&mut self, _alias: &str, _enabled: bool) -> ActionResult {
        Err("NATIVE_COMPUTER_STATUS_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn computer_batch(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_COMPUTER_BATCH_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn computer_displays(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn computer_app(&mut self, _alias: &str, _approve: bool) -> ActionResult {
        Err("NATIVE_COMPUTER_APP_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn computer_stop(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_COMPUTER_STOP_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn work_stop(&mut self, _request: Value) -> ActionResult {
        Err("NATIVE_WORK_STOP_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn work_finish(&mut self, _request: Value) -> ActionResult {
        Err("NATIVE_WORK_FINISH_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn work_context(&mut self, _request: Value) -> ActionResult {
        Err("NATIVE_WORK_CONTEXT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_location(&mut self, _alias: &str, _symbol: Option<&[u16]>, _limit: usize, _sources: usize, _explicit: bool) -> ActionResult {
        Err("NATIVE_INSPECT_LOCATION_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_impact(&mut self, _alias: &str, _symbol: Option<&[u16]>, _limit: usize, _sources: usize, _depth: usize, _paths: usize) -> ActionResult {
        Err("NATIVE_INSPECT_IMPACT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn semantic_search(&mut self, _alias: &str, _input: &search_semantic::Input, _limit: Option<f64>, _sources: usize) -> ActionResult {
        Err("NATIVE_SEMANTIC_SEARCH_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_related(&mut self, _alias: &str, _query: &[u16], _limit: usize, _sources: usize) -> ActionResult {
        Err("NATIVE_INSPECT_RELATED_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_architecture(&mut self, _alias: &str, _limit: usize, _sources: usize) -> ActionResult {
        Err("NATIVE_INSPECT_ARCHITECTURE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_audit(&mut self, _alias: &str, _limit: usize, _sources: usize) -> ActionResult {
        Err("NATIVE_INSPECT_AUDIT_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_symbol(&mut self, _alias: &str, _symbol: &[u16], _limit: usize, _sources: usize) -> ActionResult {
        Err("NATIVE_INSPECT_SYMBOL_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn process_stop(&mut self, _plan: Value) -> Result<crate::process_list::Roster, &'static str> {
        Err("PROCESS_STOP_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_trace(&mut self, _alias: &str, _symbol: &[u16], _limit: usize, _sources: usize, _depth: usize) -> ActionResult {
        Err("NATIVE_INSPECT_TRACE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn process_write(&mut self, _plan: Value) -> ActionResult {
        Err("PROCESS_WRITE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn inspect_readiness(&mut self, _alias: &str) -> ActionResult {
        Err("NATIVE_INSPECT_READINESS_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn http_probe(&mut self, _alias: &str, _prefix: &[u16], _timeout_ms: u32) -> ActionResult {
        Err("NATIVE_HTTP_PROBE_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn checks(&mut self, _alias: &str, _durable: bool, _stop: bool, _full: bool, _complete: bool) -> ActionResult {
        Err("NATIVE_CHECKS_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn diagnostics(&mut self, _alias: &str, _root: &str, _limit: usize, _stop: bool) -> ActionResult {
        Err("NATIVE_DIAGNOSTICS_UNAVAILABLE")
    }

    #[cfg(target_os = "linux")]
    fn operation_result(&mut self, _wait_ms: u64) -> ActionResult {
        Err("FALLBACK_RECOVERY_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn goal_mutation(&mut self, _intent: Value) -> ActionResult {
        Err("TASK_HISTORY_UNAVAILABLE")
    }
    #[cfg(target_os = "linux")]
    fn operation_status(&mut self) -> ActionResult {
        Err("FALLBACK_RECOVERY_UNAVAILABLE")
    }
    fn snapshot_progress(&self) -> Option<&str> { None }
    fn park_snapshot(&mut self, _progress: String) -> Result<(), &'static str> {
        Err("SNAPSHOT_CONTINUATION_UNAVAILABLE")
    }
    fn search_hints(
        &mut self,
        _labels: &[String],
        _packages: &[String],
        _graph: bool,
    ) -> ActionResult {
        Err("NATIVE_SEARCH_HINTS_UNAVAILABLE")
    }
}

impl<F: FnMut() -> Result<(), &'static str>> EffectChannel for F {
    fn started(&mut self) -> Result<(), &'static str> {
        self()
    }
}

enum ProcessObservation {
    Start,
    List,
    Read,
    Write,
    #[cfg(target_os = "linux")]
    WriteAdmitted,
    Stop,
    #[cfg(target_os = "linux")]
    StopAdmitted,
}

struct HostChannel<'a, R, W> {
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    input: &'a mut R,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    process_observation: Option<ProcessObservation>,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    diagnostics: bool,
    #[cfg(target_os = "linux")]
    ui_console: bool,
    #[cfg(target_os = "linux")]
    ui_network: bool,
    #[cfg(target_os = "linux")]
    ui_start: bool,
    #[cfg(target_os = "linux")]
    ui_interact: bool,
    #[cfg(target_os = "linux")]
    ui_navigate: bool,
    #[cfg(target_os = "linux")]
    ui_reload: bool,
    #[cfg(target_os = "linux")]
    ui_screenshot: bool,
    #[cfg(target_os = "linux")]
    ui_snapshot: bool,
    #[cfg(target_os = "linux")]
    ui_viewport: bool,
    #[cfg(target_os = "linux")]
    ui_stop: bool,
    #[cfg(target_os = "linux")]
    browser_handoff: bool,
    #[cfg(target_os = "linux")]
    browser_resume: bool,
    #[cfg(target_os = "linux")]
    browser_start: bool,
    #[cfg(target_os = "linux")]
    browser_download: bool,
    #[cfg(target_os = "linux")]
    browser_screenshot: bool,
    #[cfg(target_os = "linux")]
    browser_interact: bool,
    #[cfg(target_os = "linux")]
    browser_status: bool,
    #[cfg(target_os = "linux")]
    browser_open_tab: bool,
    #[cfg(target_os = "linux")]
    browser_stop: bool,
    #[cfg(target_os = "linux")]
    browser_close_tab: bool,
    #[cfg(target_os = "linux")]
    browser_navigate: bool,
    #[cfg(target_os = "linux")]
    browser_snapshot: bool,
    #[cfg(target_os = "linux")]
    browser_upload: bool,
    #[cfg(target_os = "linux")]
    compose: bool,
    #[cfg(target_os = "linux")]
    computer_status: bool,
    #[cfg(target_os = "linux")]
    computer_batch: bool,
    #[cfg(target_os = "linux")]
    computer_displays: bool,
    #[cfg(target_os = "linux")]
    computer_app: Option<bool>,
    #[cfg(target_os = "linux")]
    computer_stop: bool,
    #[cfg(target_os = "linux")]
    work_stop: bool,
    #[cfg(target_os = "linux")]
    work_finish: bool,
    #[cfg(target_os = "linux")]
    work_context: bool,
    #[cfg(target_os = "linux")]
    inspect_readiness: bool,
    #[cfg(target_os = "linux")]
    inspect_impact: bool,
    #[cfg(target_os = "linux")]
    semantic_search: bool,
    #[cfg(target_os = "linux")]
    inspect_related: bool,
    #[cfg(target_os = "linux")]
    inspect_architecture: bool,
    #[cfg(target_os = "linux")]
    inspect_audit: bool,
    #[cfg(target_os = "linux")]
    inspect_symbol: bool,
    #[cfg(target_os = "linux")]
    inspect_trace: bool,
    #[cfg(target_os = "linux")]
    inspect_location: Option<inspect_hover::LocationAction>,
    #[cfg(target_os = "linux")]
    http_probe: bool,
    #[cfg(target_os = "linux")]
    checks: bool,
    #[cfg(target_os = "linux")]
    work_result: bool,
    #[cfg(target_os = "linux")]
    checkpoint: bool,
    #[cfg(target_os = "linux")]
    diff: bool,
    #[cfg(target_os = "linux")]
    work_status: bool,
    #[cfg(target_os = "linux")]
    goal_mutation_enabled: bool,
    #[cfg(target_os = "linux")]
    tidy_plan: bool,
    #[cfg(target_os = "linux")]
    tidy_run: bool,
    #[cfg(target_os = "linux")]
    commit: bool,
    #[cfg(target_os = "linux")]
    push: bool,
    output: &'a mut W,
    request_id: &'a str,
    search: bool,
    started: bool,
    snapshot: bool,
    snapshot_progress: Option<String>,
    sequence: usize,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct OperationFrame {
    version: u8,
    request_id: String,
    sequence: usize,
    operation_result: Value,
}

#[cfg(target_os = "linux")]
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StatusFrame {
    version: u8,
    request_id: String,
    sequence: usize,
    operation_status: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct HintFrame {
    version: u8,
    request_id: String,
    sequence: usize,
    search_hints: Value,
}

impl<R: BufRead, W: Write> EffectChannel for HostChannel<'_, R, W> {
    fn started(&mut self) -> Result<(), &'static str> {
        let fail = "NATIVE_ACTION_UNAVAILABLE";
        if self.started
            || !crate::frames::write_stdio_reply(
                self.output,
                &json!({"version":VERSION, "requestId":self.request_id, "running":true}),
                true,
            )
            .map_err(|_| fail)?
        {
            return Err(fail);
        }
        self.started = true;
        Ok(())
    }

    #[cfg(target_os = "linux")]
    fn commit_probe(&mut self, probe: Value) -> ActionResult {
        use std::io::Read;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Facts {
            version: u8,
            request_id: String,
            sequence: usize,
            commit_facts: Value,
        }
        let fail = if self.push { "PUBLISH_PUSH_UNAVAILABLE" } else { "PUBLISH_COMMIT_UNAVAILABLE" };
        const LIMIT: usize = 8 * 1024 * 1024;
        let step = probe.get("step").and_then(Value::as_str).ok_or(fail)?;
        let (first, final_step, maximum) = if self.push { ("pushOpen", "pushExecute", 6) } else { ("open", "close", 10) };
        if !self.started || !self.commit || self.sequence >= maximum
            || (self.sequence == 0) != (step == first)
        {
            return Err(fail);
        }
        let last = step == final_step;
        // A failed turn must never be re-issued, especially after publication.
        self.commit = false;
        self.sequence += 1;
        let out = json!({"version":VERSION,"requestId":self.request_id,
            "sequence":self.sequence,"commitProbe":probe});
        if !crate::frames::write_stdio_reply(self.output,&out,true).map_err(|_|fail)? {
            return Err(fail);
        }
        let mut bytes = Vec::new();
        Read::take(&mut *self.input, LIMIT as u64 + 1)
            .read_until(b'\n', &mut bytes).map_err(|_| fail)?;
        if bytes.len() > LIMIT || bytes.pop() != Some(b'\n') || bytes.contains(&b'\r') {
            return Err(fail);
        }
        let facts: Facts = serde_json::from_slice(&bytes).map_err(|_| fail)?;
        if facts.version != VERSION || facts.request_id != self.request_id || facts.sequence != self.sequence {
            return Err(fail);
        }
        if last && !self.input.fill_buf().map_err(|_| fail)?.is_empty() {
            return Err(fail);
        }
        self.commit = !last;
        Ok(facts.commit_facts)
    }

    #[cfg(target_os = "linux")]
    fn tidy_probe(&mut self, probe: Value) -> ActionResult {
        use std::io::Read;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Facts {
            version: u8,
            request_id: String,
            sequence: usize,
            tidy_facts: Value,
        }
        let fail = if self.tidy_run { "TIDY_RUN_UNAVAILABLE" } else { "TIDY_PLAN_UNAVAILABLE" };
        const LIMIT: usize = 8 * 1024 * 1024;
        let steps: &[&str] = if self.tidy_run {
            &["inventory", "labels", "grant", "applyJournal"]
        } else {
            &["inventory", "labels", "journal"]
        };
        let expected = steps.get(self.sequence).copied().ok_or(fail)?;
        if !self.started || !self.tidy_plan || probe.get("step").and_then(Value::as_str) != Some(expected) {
            return Err(fail);
        }
        // A failed turn must never be re-issued, especially after publication.
        self.tidy_plan = false;
        self.sequence += 1;
        let out = json!({"version":VERSION,"requestId":self.request_id,
            "sequence":self.sequence,"tidyProbe":probe});
        if !crate::frames::write_stdio_reply(self.output,&out,true).map_err(|_|fail)? {
            return Err(fail);
        }
        let mut bytes = Vec::new();
        Read::take(&mut *self.input, LIMIT as u64 + 1)
            .read_until(b'\n', &mut bytes).map_err(|_| fail)?;
        if bytes.len() > LIMIT || bytes.pop() != Some(b'\n') || bytes.contains(&b'\r') {
            return Err(fail);
        }
        let facts: Facts = serde_json::from_slice(&bytes).map_err(|_| fail)?;
        if facts.version != VERSION || facts.request_id != self.request_id || facts.sequence != self.sequence {
            return Err(fail);
        }
        let last = matches!(expected, "journal" | "applyJournal")
            || expected == "inventory" && facts.tidy_facts.get("hasTaskIntegrity") == Some(&Value::Bool(false));
        if last && !self.input.fill_buf().map_err(|_| fail)?.is_empty() {
            return Err(fail);
        }
        self.tidy_plan = !last;
        Ok(facts.tidy_facts)
    }

    #[cfg(target_os = "linux")]
    fn diff_probe(&mut self, probe: Value) -> ActionResult {
        use std::io::Read;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Facts {
            version: u8,
            request_id: String,
            sequence: usize,
            diff_facts: Value,
        }
        const FAIL: &str = "REVIEW_DIFF_UNAVAILABLE";
        // At most one observation per admitted entry, bounded separately by
        // the private frame limit and the public presentation budget.
        if !self.started || !self.diff || self.sequence >= 131_075 {
            return Err(FAIL);
        }
        let last = probe.get("step").and_then(Value::as_str) == Some("summaries");
        self.diff = !last;
        self.sequence += 1;
        let request = json!({"version":VERSION,"requestId":self.request_id,
            "sequence":self.sequence,"diffProbe":probe});
        if !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| FAIL)? {
            return Err(FAIL);
        }
        // A bounded observation may contain a 5 MiB diff plus JSON escapes,
        // not an inbound public MCP frame. Never increase the public limit.
        let cap = relai_review_replay::MAX_RECORD_BYTES;
        let mut bytes = Vec::new();
        Read::take(&mut *self.input, cap as u64 + 1)
            .read_until(b'\n', &mut bytes)
            .map_err(|_| FAIL)?;
        if bytes.len() > cap
            || bytes.pop() != Some(b'\n')
            || bytes.contains(&b'\r')
            || (last && !self.input.fill_buf().map_err(|_| FAIL)?.is_empty())
        {
            return Err(FAIL);
        }
        let facts = serde_json::from_slice::<Facts>(&bytes).map_err(|_| FAIL)?;
        if facts.version != VERSION || facts.request_id != self.request_id || facts.sequence != self.sequence {
            return Err(FAIL);
        }
        Ok(facts.diff_facts)
    }

    #[cfg(target_os = "linux")]
    fn checkpoint_review(
        &mut self, alias: &str, root: &str, work: Option<&str>, scope: &str,
    ) -> Result<String, &'static str> {
        use std::io::Read;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Review<'a> {
            version: u8,
            request_id: String,
            #[serde(borrow)]
            checkpoint_review: &'a serde_json::value::RawValue,
        }
        let fail = "REVIEW_CHECKPOINT_UNAVAILABLE";
        if !self.started || !std::mem::take(&mut self.checkpoint) {
            return Err(fail);
        }
        let request = json!({"version":VERSION,"requestId":self.request_id,
            "checkpointReview":{"workspace":alias,"root":root,"workId":work,"scope":scope}});
        if !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| fail)? {
            return Err(fail);
        }
        // This is a single final host turn. Require LF and EOF, not a prefix
        // that could conceal another observation or a second invocation.
        let cap = relai_review_replay::MAX_RECORD_BYTES;
        let mut bytes = Vec::new();
        Read::take(&mut *self.input, cap as u64 + 1).read_to_end(&mut bytes).map_err(|_| fail)?;
        if bytes.len() > cap || bytes.pop() != Some(b'\n') || bytes.contains(&b'\n') || bytes.contains(&b'\r') {
            return Err(fail);
        }
        let answer = serde_json::from_slice::<Review<'_>>(&bytes).map_err(|_| fail)?;
        if answer.version != VERSION || answer.request_id != self.request_id {
            return Err(fail);
        }
        Ok(answer.checkpoint_review.get().to_owned())
    }

    #[cfg(target_os = "linux")]
    fn process_roster(&mut self) -> Result<crate::process_list::Roster, &'static str> {
        if !self.started {
            return Err("PROCESS_LIST_UNAVAILABLE");
        }
        let observation = self.process_observation.take().ok_or("PROCESS_LIST_UNAVAILABLE")?;
        if matches!(observation, ProcessObservation::WriteAdmitted) {
            return Err("PROCESS_WRITE_UNAVAILABLE");
        }
        if matches!(observation, ProcessObservation::StopAdmitted) {
            return Err("PROCESS_STOP_UNAVAILABLE");
        }
        let write = matches!(observation, ProcessObservation::Write);
        let stop = matches!(observation, ProcessObservation::Stop);
        let roster = crate::process_list::read_roster(
            self.input, self.request_id, !matches!(observation, ProcessObservation::List | ProcessObservation::Start), !write && !stop,
        )?;
        if write {
            self.process_observation = Some(ProcessObservation::WriteAdmitted);
        } else if stop {
            self.process_observation = Some(ProcessObservation::StopAdmitted);
        }
        Ok(roster)
    }

    #[cfg(target_os = "linux")]
    fn process_stop(&mut self, plan: Value) -> Result<crate::process_list::Roster, &'static str> {
        if !self.started || !matches!(self.process_observation.take(), Some(ProcessObservation::StopAdmitted)) {
            return Err("PROCESS_STOP_UNAVAILABLE");
        }
        crate::process_list::stop_delivery(self.input, self.output, self.request_id, plan)
    }

    #[cfg(target_os = "linux")]
    fn process_write(&mut self, plan: Value) -> ActionResult {
        if !self.started || !matches!(self.process_observation.take(), Some(ProcessObservation::WriteAdmitted)) {
            return Err("PROCESS_WRITE_UNAVAILABLE");
        }
        crate::process_list::deliver(self.input, self.output, self.request_id, plan)
    }

    #[cfg(target_os = "linux")]
    fn ui_start(&mut self, alias: &str, size: [u16; 2], timeout_ms: u64, headless: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_start) {
            return Err("NATIVE_UI_START_UNAVAILABLE");
        }
        ui_stop::start(self.input, self.output, self.request_id, alias, size, timeout_ms, headless)
    }

    #[cfg(target_os = "linux")]
    fn ui_interact(&mut self, alias: &str, order: ui_stop::InteractionOrder) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_interact) {
            return Err("NATIVE_UI_INTERACT_UNAVAILABLE");
        }
        ui_stop::interact(self.input, self.output, self.request_id, alias, order)
    }

    #[cfg(target_os = "linux")]
    fn ui_navigate(&mut self, alias: &str, timeout_ms: u64) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_navigate) {
            return Err("NATIVE_UI_NAVIGATE_UNAVAILABLE");
        }
        ui_stop::navigate(self.input, self.output, self.request_id, alias, timeout_ms)
    }

    #[cfg(target_os = "linux")]
    fn ui_reload(&mut self, alias: &str, timeout_ms: u64) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_reload) {
            return Err("NATIVE_UI_RELOAD_UNAVAILABLE");
        }
        ui_stop::reload(self.input, self.output, self.request_id, alias, timeout_ms)
    }

    #[cfg(target_os = "linux")]
    fn ui_screenshot(&mut self, alias: &str, full_page: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_screenshot) {
            return Err("NATIVE_UI_SCREENSHOT_UNAVAILABLE");
        }
        ui_stop::screenshot(self.input, self.output, self.request_id, alias, full_page)
    }

    #[cfg(target_os = "linux")]
    fn ui_snapshot(&mut self, alias: &str, timeout_ms: u64) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_snapshot) {
            return Err("NATIVE_UI_SNAPSHOT_UNAVAILABLE");
        }
        ui_stop::snapshot(self.input, self.output, self.request_id, alias, timeout_ms)
    }

    #[cfg(target_os = "linux")]
    fn ui_console(&mut self, alias: &str, limit: u16, clear: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_console) {
            return Err("NATIVE_UI_CONSOLE_UNAVAILABLE");
        }
        ui_stop::console(self.input, self.output, self.request_id, alias, limit, clear)
    }
    #[cfg(target_os = "linux")]
    fn ui_network(&mut self, alias: &str, limit: u16, clear: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_network) {
            return Err("NATIVE_UI_NETWORK_UNAVAILABLE");
        }
        ui_stop::network(self.input, self.output, self.request_id, alias, limit, clear)
    }
    #[cfg(target_os = "linux")]
    fn ui_viewport(&mut self, alias: &str, size: [u16; 2]) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_viewport) {
            return Err("NATIVE_UI_VIEWPORT_UNAVAILABLE");
        }
        ui_stop::resize(self.input, self.output, self.request_id, alias, size)
    }
    #[cfg(target_os = "linux")]
    fn ui_stop(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.ui_stop) {
            return Err("NATIVE_UI_STOP_UNAVAILABLE");
        }
        ui_stop::run(self.input, self.output, self.request_id, alias)
    }
    #[cfg(target_os = "linux")]
    fn browser_handoff(&mut self, alias: &str, order: browser_handoff::Order) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_handoff) {
            return Err("NATIVE_BROWSER_HANDOFF_UNAVAILABLE");
        }
        browser_handoff::run(self.input, self.output, self.request_id, alias, order)
    }

    #[cfg(target_os = "linux")]
    fn browser_open_tab(&mut self, alias: &str, destination: browser_open_tab::Destination, timeout: u64) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_open_tab) {
            return Err("NATIVE_BROWSER_OPEN_TAB_UNAVAILABLE");
        }
        browser_open_tab::run(self.input, self.output, self.request_id, alias, destination, timeout)
    }

    #[cfg(target_os = "linux")]
    fn browser_download(&mut self, alias: &str, intent: &browser_download::Intent<'_>) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_download) {
            return Err("NATIVE_BROWSER_DOWNLOAD_UNAVAILABLE");
        }
        browser_download::run(self.input, self.output, self.request_id, alias, intent)
    }

    #[cfg(target_os = "linux")]
    fn browser_screenshot(&mut self, alias: &str, full_page: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_screenshot) {
            return Err("NATIVE_BROWSER_SCREENSHOT_UNAVAILABLE");
        }
        browser_screenshot::run(self.input, self.output, self.request_id, alias, full_page)
    }

    #[cfg(target_os = "linux")]
    fn browser_resume(&mut self, alias: &str, turn: browser_resume::Turn) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_resume) {
            return Err("NATIVE_BROWSER_RESUME_UNAVAILABLE");
        }
        browser_resume::run(self.input, self.output, self.request_id, alias, turn)
    }

    #[cfg(target_os = "linux")]
    fn browser_start(&mut self, alias: &str, order: browser_start::Order) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_start) {
            return Err("NATIVE_BROWSER_START_UNAVAILABLE");
        }
        browser_start::run(self.input, self.output, self.request_id, alias, order)
    }
    #[cfg(target_os = "linux")]
    fn browser_interact(&mut self, alias: &str, order: browser_interact::Order) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_interact) {
            return Err("NATIVE_BROWSER_INTERACT_UNAVAILABLE");
        }
        browser_interact::run(self.input, self.output, self.request_id, alias, order)
    }
    #[cfg(target_os = "linux")]
    fn browser_status(&mut self, alias: &str, action: &str, detail: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_status) {
            return Err("NATIVE_BROWSER_STATUS_UNAVAILABLE");
        }
        browser_status::run(self.input, self.output, self.request_id, alias, action, detail)
    }
    #[cfg(target_os = "linux")]
    fn browser_stop(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_stop) {
            return Err("NATIVE_BROWSER_STOP_UNAVAILABLE");
        }
        ui_stop::run_browser(self.input, self.output, self.request_id, alias)
    }
    #[cfg(target_os = "linux")]
    fn browser_close_tab(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_close_tab) {
            return Err("NATIVE_BROWSER_CLOSE_TAB_UNAVAILABLE");
        }
        browser_close_tab::run(self.input, self.output, self.request_id, alias)
    }
    #[cfg(target_os = "linux")]
    fn browser_navigate(&mut self, alias: &str, timeout: u64) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_navigate) {
            return Err("NATIVE_BROWSER_NAVIGATE_UNAVAILABLE");
        }
        browser_navigate::navigate(self.input, self.output, self.request_id, alias, timeout)
    }
    #[cfg(target_os = "linux")]
    fn browser_snapshot(&mut self, alias: &str, detail: &str, timeout: u64) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.browser_snapshot) {
            return Err("NATIVE_BROWSER_SNAPSHOT_UNAVAILABLE");
        }
        browser_snapshot::run(self.input, self.output, self.request_id, alias, detail, timeout)
    }
    #[cfg(target_os = "linux")]
    fn browser_upload(&mut self, file: &std::fs::Metadata, timeout: u64) -> Result<(), &'static str> {
        if !self.started || !std::mem::take(&mut self.browser_upload) {
            return Err("NATIVE_BROWSER_UPLOAD_UNAVAILABLE");
        }
        browser_upload::run(self.input, self.output, self.request_id, file, timeout)
    }
    #[cfg(target_os = "linux")]
    fn compose(&mut self, timeout: u64, has_owner: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.compose) {
            return Err("NATIVE_COMPOSE_UNAVAILABLE");
        }
        compose::run(self.input, self.output, self.request_id, timeout, has_owner)
    }
    #[cfg(target_os = "linux")]
    fn computer_status(&mut self, alias: &str, enabled: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.computer_status) {
            return Err("NATIVE_COMPUTER_STATUS_UNAVAILABLE");
        }
        computer_status::run(self.input, self.output, self.request_id, alias, enabled)
    }
    #[cfg(target_os = "linux")]
    fn computer_batch(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.computer_batch) {
            return Err("NATIVE_COMPUTER_BATCH_UNAVAILABLE");
        }
        computer_batch::run(self.input, self.output, self.request_id, alias)
    }
    #[cfg(target_os = "linux")]
    fn computer_displays(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.computer_displays) {
            return Err("NATIVE_COMPUTER_DISPLAYS_UNAVAILABLE");
        }
        computer_status::displays(alias)
    }
    #[cfg(target_os = "linux")]
    fn computer_app(&mut self, alias: &str, approve: bool) -> ActionResult {
        if !self.started || self.computer_app.take() != Some(approve) {
            return Err("NATIVE_COMPUTER_APP_UNAVAILABLE");
        }
        computer_status::app(self.input, self.output, self.request_id, alias, approve)
    }
    #[cfg(target_os = "linux")]
    fn computer_stop(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.computer_stop) {
            return Err("NATIVE_COMPUTER_STOP_UNAVAILABLE");
        }
        computer_status::stop(self.input, self.output, self.request_id, alias)
    }
    #[cfg(target_os = "linux")]
    fn work_stop(&mut self, request: Value) -> ActionResult {
        use std::io::Read;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Facts {
            version: u8,
            request_id: String,
            stop_receipt: Value,
        }
        const FAIL: &str = "NATIVE_WORK_STOP_UNAVAILABLE";
        if !self.started || !std::mem::take(&mut self.work_stop) {
            return Err(FAIL);
        }
        let message = json!({"version":VERSION, "requestId":self.request_id, "stopRequest":request});
        if !crate::frames::write_stdio_reply(self.output, &message, true).map_err(|_| FAIL)? {
            return Err(FAIL);
        }
        // A single correlated acknowledgement, then EOF. Never replay a
        // cancellation request if the receipt or its terminal frame is lost.
        const MAX: usize = 1024 * 1024;
        let mut bytes = Vec::new();
        Read::take(&mut *self.input, MAX as u64 + 1).read_to_end(&mut bytes).map_err(|_| FAIL)?;
        if bytes.len() > MAX || bytes.pop() != Some(b'\n') || bytes.contains(&b'\n') || bytes.contains(&b'\r') {
            return Err(FAIL);
        }
        let facts = serde_json::from_slice::<Facts>(&bytes).map_err(|_| FAIL)?;
        if facts.version != VERSION || facts.request_id != self.request_id {
            return Err(FAIL);
        }
        Ok(facts.stop_receipt)
    }

    #[cfg(target_os = "linux")]
    fn work_context(&mut self, request: Value) -> ActionResult {
        use std::io::Read;
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Facts {
            version: u8,
            request_id: String,
            context_facts: Value,
        }
        const FAIL: &str = "NATIVE_WORK_CONTEXT_UNAVAILABLE";
        if !self.started || !std::mem::take(&mut self.work_context) {
            return Err(FAIL);
        }
        let message = json!({"version":VERSION, "requestId":self.request_id, "contextRequest":request});
        if !crate::frames::write_stdio_reply(self.output, &message, true).map_err(|_| FAIL)? {
            return Err(FAIL);
        }
        // One correlated, terminal observation. It carries measured metadata
        // only, never a profile, caller-selected path or public action body.
        const MAX: usize = 64 * 1024;
        let mut bytes = Vec::new();
        Read::take(&mut *self.input, MAX as u64 + 1).read_to_end(&mut bytes).map_err(|_| FAIL)?;
        if bytes.len() > MAX || bytes.pop() != Some(b'\n') || bytes.contains(&b'\n') || bytes.contains(&b'\r') {
            return Err(FAIL);
        }
        let facts = serde_json::from_slice::<Facts>(&bytes).map_err(|_| FAIL)?;
        if facts.version != VERSION || facts.request_id != self.request_id {
            return Err(FAIL);
        }
        Ok(facts.context_facts)
    }
    #[cfg(target_os = "linux")]
    fn inspect_location(&mut self, alias: &str, symbol: Option<&[u16]>, limit: usize, sources: usize, explicit: bool) -> ActionResult {
        if !self.started {
            return Err("NATIVE_INSPECT_LOCATION_UNAVAILABLE");
        }
        let action = self.inspect_location.take().ok_or("NATIVE_INSPECT_LOCATION_UNAVAILABLE")?;
        inspect_hover::run(self.input, self.output, self.request_id, alias, symbol, limit, sources, explicit, action)
    }

    #[cfg(target_os = "linux")]
    fn inspect_impact(&mut self, alias: &str, symbol: Option<&[u16]>, limit: usize, sources: usize, depth: usize, paths: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_impact) {
            return Err("NATIVE_INSPECT_IMPACT_UNAVAILABLE");
        }
        inspect_impact::run(self.input, self.output, self.request_id, inspect_impact::Plan {
            alias, symbol, limit, sources, depth, paths,
        })
    }

    #[cfg(target_os = "linux")]
    fn semantic_search(&mut self, alias: &str, input: &search_semantic::Input, limit: Option<f64>, sources: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.semantic_search) {
            return Err("NATIVE_SEMANTIC_SEARCH_UNAVAILABLE");
        }
        search_semantic::run(self.input, self.output, self.request_id, alias, input, limit, sources)
    }
    #[cfg(target_os = "linux")]
    fn inspect_related(&mut self, alias: &str, query: &[u16], limit: usize, sources: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_related) {
            return Err("NATIVE_INSPECT_RELATED_UNAVAILABLE");
        }
        inspect_related::run(self.input, self.output, self.request_id, alias, query, limit, sources)
    }
    #[cfg(target_os = "linux")]
    fn inspect_architecture(&mut self, alias: &str, limit: usize, sources: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_architecture) {
            return Err("NATIVE_INSPECT_ARCHITECTURE_UNAVAILABLE");
        }
        inspect_architecture::run(self.input, self.output, self.request_id, alias, limit, sources).map(|(body, _)| body)
    }
    #[cfg(target_os = "linux")]
    fn inspect_audit(&mut self, alias: &str, limit: usize, sources: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_audit) {
            return Err("NATIVE_INSPECT_AUDIT_UNAVAILABLE");
        }
        inspect_audit::run(self.input, self.output, self.request_id, alias, limit, sources)
    }
    #[cfg(target_os = "linux")]
    fn inspect_symbol(&mut self, alias: &str, symbol: &[u16], limit: usize, sources: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_symbol) {
            return Err("NATIVE_INSPECT_SYMBOL_UNAVAILABLE");
        }
        inspect_symbol::run(self.input, self.output, self.request_id, alias, symbol, limit, sources)
    }
    #[cfg(target_os = "linux")]
    fn inspect_trace(&mut self, alias: &str, symbol: &[u16], limit: usize, sources: usize, depth: usize) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_trace) {
            return Err("NATIVE_INSPECT_TRACE_UNAVAILABLE");
        }
        inspect_trace::run(self.input, self.output, self.request_id, alias, symbol, limit, sources, depth)
    }

    #[cfg(target_os = "linux")]
    fn inspect_readiness(&mut self, alias: &str) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.inspect_readiness) {
            return Err("NATIVE_INSPECT_READINESS_UNAVAILABLE");
        }
        inspect_readiness::run(self.input, self.output, self.request_id, alias)
    }

    #[cfg(target_os = "linux")]
    fn http_probe(&mut self, alias: &str, prefix: &[u16], timeout_ms: u32) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.http_probe) {
            return Err("NATIVE_HTTP_PROBE_UNAVAILABLE");
        }
        http_probe::run(self.input, self.output, self.request_id, alias, prefix, timeout_ms)
    }

    #[cfg(target_os = "linux")]
    fn checks(&mut self, alias: &str, durable: bool, stop: bool, full: bool, complete: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.checks) {
            return Err("NATIVE_CHECKS_UNAVAILABLE");
        }
        checks::run(self.input, self.output, self.request_id, alias,
            checks::Options {durable, stop, full, complete})
    }

    #[cfg(target_os = "linux")]
    fn diagnostics(&mut self, alias: &str, root: &str, limit: usize, stop: bool) -> ActionResult {
        if !self.started || !std::mem::take(&mut self.diagnostics) {
            return Err("NATIVE_DIAGNOSTICS_UNAVAILABLE");
        }
        diagnostics::run(self.input, self.output, self.request_id, alias, root, limit, stop)
    }

    #[cfg(target_os = "linux")]
    fn operation_result(&mut self, wait_ms: u64) -> ActionResult {
        let fail = "FALLBACK_RECOVERY_UNAVAILABLE";
        if !self.work_result || !self.started || self.sequence >= 2 || wait_ms > 5000
            || (self.sequence == 0) != (wait_ms == 0)
        {
            return Err(fail);
        }
        self.sequence += 1;
        let request = json!({
            "version":VERSION, "requestId":self.request_id, "sequence":self.sequence,
            "operationResult":{"waitMs":wait_ms}
        });
        // Keep the ordinary LF framing but bound the source *before*
        // read_until. Missing LF at this tighter cap is a failed turn.
        let mut limited = std::io::Read::take(&mut *self.input, 64 * 1024);
        let mut bytes = Vec::with_capacity(64 * 1024);
        if !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| fail)?
            || !crate::frames::read_stdio_frame(&mut limited, &mut bytes, true).map_err(|_| fail)?
        {
            return Err(fail);
        }
        let frame = serde_json::from_slice::<OperationFrame>(&bytes).map_err(|_| fail)?;
        if frame.version != VERSION || frame.request_id != self.request_id
            || frame.sequence != self.sequence || !frame.operation_result.is_object()
        {
            return Err(fail);
        }
        Ok(frame.operation_result)
    }

    #[cfg(target_os = "linux")]
    fn work_finish(&mut self, intent: Value) -> ActionResult {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Reply {
            version: u8,
            request_id: String,
            sequence: usize,
            finish_facts: Value,
        }
        let fail = "NATIVE_WORK_FINISH_UNAVAILABLE";
        if !self.work_finish || !self.started || self.sequence >= 2 {
            return Err(fail);
        }
        self.sequence += 1;
        let request = json!({
            "version":VERSION, "requestId":self.request_id, "sequence":self.sequence,
            "finishRequest":intent
        });
        let mut limited = std::io::Read::take(&mut *self.input, 4096);
        let mut bytes = Vec::with_capacity(4096);
        if !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| fail)?
            || !crate::frames::read_stdio_frame(&mut limited, &mut bytes, true).map_err(|_| fail)?
        {
            return Err(fail);
        }
        let frame = serde_json::from_slice::<Reply>(&bytes).map_err(|_| fail)?;
        if frame.version != VERSION || frame.request_id != self.request_id
            || frame.sequence != self.sequence || !frame.finish_facts.is_object()
        {
            return Err(fail);
        }
        Ok(frame.finish_facts)
    }

    #[cfg(target_os = "linux")]
    fn goal_mutation(&mut self, intent: Value) -> ActionResult {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct Reply {
            version: u8,
            request_id: String,
            sequence: usize,
            goal_mutation: Value,
        }
        let fail = "TASK_HISTORY_UNAVAILABLE";
        if !self.goal_mutation_enabled || !self.started || self.sequence >= 2 {
            return Err(fail);
        }
        self.sequence += 1;
        let request = json!({
            "version":VERSION, "requestId":self.request_id, "sequence":self.sequence,
            "goalMutation":intent
        });
        let mut limited = std::io::Read::take(&mut *self.input, 1024);
        let mut bytes = Vec::with_capacity(1024);
        if !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| fail)?
            || !crate::frames::read_stdio_frame(&mut limited, &mut bytes, true).map_err(|_| fail)?
        {
            return Err(fail);
        }
        let frame = serde_json::from_slice::<Reply>(&bytes).map_err(|_| fail)?;
        if frame.version != VERSION || frame.request_id != self.request_id
            || frame.sequence != self.sequence || !frame.goal_mutation.is_object()
        {
            return Err(fail);
        }
        Ok(frame.goal_mutation)
    }

    #[cfg(target_os = "linux")]
    fn operation_status(&mut self) -> ActionResult {
        let fail = "FALLBACK_RECOVERY_UNAVAILABLE";
        if !self.work_status || !self.started || self.sequence >= 32 {
            return Err(fail);
        }
        self.sequence += 1;
        let request = json!({
            "version":VERSION, "requestId":self.request_id, "sequence":self.sequence,
            "operationStatus":true
        });
        // Keep the ordinary LF framing but bound the source *before*
        // read_until. Missing LF at this tighter cap is a failed turn.
        let mut limited = std::io::Read::take(&mut *self.input, 64 * 1024);
        let mut bytes = Vec::with_capacity(64 * 1024);
        if !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| fail)?
            || !crate::frames::read_stdio_frame(&mut limited, &mut bytes, true).map_err(|_| fail)?
        {
            return Err(fail);
        }
        let frame = serde_json::from_slice::<StatusFrame>(&bytes).map_err(|_| fail)?;
        if frame.version != VERSION || frame.request_id != self.request_id
            || frame.sequence != self.sequence || !frame.operation_status.is_object()
        {
            return Err(fail);
        }
        Ok(frame.operation_status)
    }

    fn snapshot_progress(&self) -> Option<&str> {
        self.snapshot_progress.as_deref().filter(|_| self.started && self.snapshot)
    }

    fn park_snapshot(&mut self, progress: String) -> Result<(), &'static str> {
        let fail = "SNAPSHOT_CONTINUATION_UNAVAILABLE";
        if !self.started || !self.snapshot || progress.len() > 512 * 1024
            || !crate::frames::write_stdio_reply(
                self.output,
                &json!({"version":VERSION,"requestId":self.request_id,"snapshotProgress":progress}),
                true,
            ).map_err(|_|fail)?
        {
            return Err(fail);
        }
        self.snapshot = false;
        Ok(())
    }

    fn search_hints(
        &mut self,
        labels: &[String],
        packages: &[String],
        graph: bool,
    ) -> ActionResult {
        let fail = "NATIVE_SEARCH_HINTS_UNAVAILABLE";
        if !self.search
            || !self.started
            || self.sequence >= 8
            || !(1..=1000).contains(&labels.len())
            || packages.len() > 2000
        {
            return Err(fail);
        }
        self.sequence += 1;
        let request = json!({
            "version":VERSION, "requestId":self.request_id, "sequence":self.sequence,
            "searchHints":{"labels":labels, "packages":packages, "graph":graph}
        });
        if serde_json::to_vec(&request).map_err(|_| fail)?.len() > 5 * 1024 * 1024
            || !crate::frames::write_stdio_reply(self.output, &request, true).map_err(|_| fail)?
        {
            return Err(fail);
        }
        let mut bytes = Vec::new();
        if !crate::frames::read_stdio_frame(self.input, &mut bytes, true).map_err(|_| fail)?
            || bytes.len() > 64 * 1024
        {
            return Err(fail);
        }
        let response = serde_json::from_slice::<HintFrame>(&bytes).map_err(|_| fail)?;
        if response.version != VERSION
            || response.request_id != self.request_id
            || response.sequence != self.sequence
            || !response.search_hints.is_object()
        {
            return Err(fail);
        }
        Ok(response.search_hints)
    }
}

type EffectStarted<'a> = &'a mut dyn EffectChannel;

fn is_text_action(arguments: &Map<String, Value>) -> bool {
    match arguments.get("action") {
        Some(Value::String(action)) if action.trim() == "text" => true,
        Some(Value::String(action)) if !action.trim().is_empty() => false,
        Some(Value::String(_)) | None => arguments
            .get("pattern")
            .and_then(Value::as_str)
            .is_some_and(|s| !s.trim().is_empty()),
        _ => false,
    }
}

// Correlation is the validated original frame ID, not a field from Go. The
// owner can bind its short-lived Work handoff to this same invocation without
// adding a caller-selected lease or a second wire token.
type PreparedEffect = Box<dyn FnOnce(&str, EffectStarted<'_>) -> ActionResult>;

pub struct InstalledPreparedAction {
    pub scope: InstalledPreparedScope,
    pub execute: PreparedEffect,
}

pub enum InstalledAction {
    // resources/read is not a tools/call operation. A pre-effect tool
    // refusal can also finish without entering the queue.
    Complete(ActionResult),
    Ready(InstalledPreparedAction),
    WorkScope {
        intent: Value,
        settle: Box<dyn FnOnce(Value) -> Result<InstalledPreparedAction, &'static str>>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SettlementFrame {
    version: u8,
    request_id: String,
    work_scope_ack: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RunFrame {
    version: u8,
    request_id: String,
    run_admitted: bool,
    #[serde(default)]
    snapshot_progress: Option<String>,
}

fn pre_effect_refusal(value: &Value) -> bool {
    value.as_object().is_some_and(|body| {
        body.len() == 3
            && value["ok"] == false
            && value["errorCode"].as_str().is_some_and(|code| {
                !code.is_empty()
                    && code.len() <= 80
                    && code
                        .bytes()
                        .all(|ch| ch.is_ascii_uppercase() || ch.is_ascii_digit() || ch == b'_')
            })
            && value["error"]
                .as_str()
                .is_some_and(|error| !error.is_empty() && error.len() <= 3000)
    })
}

fn action_reply(request_id: String, result: ActionResult) -> Value {
    match result {
        Ok(value) => {
            json!({"version": VERSION, "requestId": request_id, "ok": true, "value": value})
        }
        Err(code) => {
            let code = if !code.is_empty()
                && code.len() <= 80
                && code
                    .bytes()
                    .all(|ch| ch.is_ascii_uppercase() || ch == b'_' || ch.is_ascii_digit())
            {
                code
            } else {
                "NATIVE_ACTION_UNAVAILABLE"
            };
            json!({"version": VERSION, "requestId": request_id, "ok": false, "errorCode": code})
        }
    }
}

#[derive(Clone, Copy, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeReadDispatch {
    method: &'static str,
    routed_binding: &'static str,
    transport: &'static str,
}

fn observed_read(
    transport: InstalledTransport,
    request: &InstalledRequest,
) -> Option<NativeReadDispatch> {
    let (method, routed_binding) = match request {
        InstalledRequest::Call {
            tool: InstalledTool::Read,
            ..
        } => ("tools/call", "relai_read:default"),
        InstalledRequest::Call {
            tool: InstalledTool::Snapshot,
            ..
        } => ("tools/call", "relai_snapshot:default"),
        InstalledRequest::Call {
            tool: InstalledTool::Process, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("list") =>
            ("tools/call", "relai_process:list"),
        InstalledRequest::Call {
            tool: InstalledTool::Process, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("read") =>
            ("tools/call", "relai_process:read"),
        InstalledRequest::Call {
            tool: InstalledTool::Process, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("write") =>
            ("tools/call", "relai_process:write"),
        InstalledRequest::Call {
            tool: InstalledTool::Process, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("start") =>
            ("tools/call", "relai_process:start"),
        InstalledRequest::Call {
            tool: InstalledTool::Process, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("stop") =>
            ("tools/call", "relai_process:stop"),
        InstalledRequest::Call {
            tool: InstalledTool::Changes, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("checkpoint") =>
            ("tools/call", "relai_changes:checkpoint"),
        InstalledRequest::Call {
            tool: InstalledTool::Edit, ..
        } => ("tools/call", "relai_edit:default"),
        InstalledRequest::Call {
            tool: InstalledTool::Publish, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("push") =>
            ("tools/call", "relai_publish:push"),
        InstalledRequest::Call {
            tool: InstalledTool::Publish, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("draft_pr") =>
            ("tools/call", "relai_publish:draft_pr"),
        InstalledRequest::Call {
            tool: InstalledTool::Publish, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("commit") =>
            ("tools/call", "relai_publish:commit"),
        InstalledRequest::Call {
            tool: InstalledTool::Changes, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("diff") =>
            ("tools/call", "relai_changes:diff"),
        InstalledRequest::Call {
            tool: InstalledTool::Changes, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("restore") =>
            ("tools/call", "relai_changes:restore"),
        InstalledRequest::Call {
            tool: InstalledTool::Changes, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("tidy_plan") =>
            ("tools/call", "relai_changes:tidy_plan"),
        InstalledRequest::Call {
            tool: InstalledTool::Changes, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("tidy_run") =>
            ("tools/call", "relai_changes:tidy_run"),
        InstalledRequest::Call {
            tool: InstalledTool::Changes,
            ..
        } => ("tools/call", "relai_changes:replay"),
        InstalledRequest::Call {
            tool: InstalledTool::Work,
            arguments,
            ..
        } if arguments.get("action").and_then(Value::as_str) == Some("goal_status") => {
            ("tools/call", "relai_work:goal_status")
        }
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("goal_pause") =>
            ("tools/call", "relai_work:goal_pause"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("goal_stop") =>
            ("tools/call", "relai_work:goal_stop"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("goal_resume") =>
            ("tools/call", "relai_work:goal_resume"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("goal_update") =>
            ("tools/call", "relai_work:goal_update"),
        InstalledRequest::Call {
            tool: InstalledTool::Work,
            arguments,
            ..
        } if arguments.get("action").and_then(Value::as_str) == Some("history") => {
            ("tools/call", "relai_work:history")
        }
        InstalledRequest::Call {
            tool: InstalledTool::Validate, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("diagnostics") =>
            ("tools/call", "relai_validate:diagnostics"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("stop") =>
            ("tools/call", "relai_ui:stop"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("viewport") =>
            ("tools/call", "relai_ui:viewport"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("console") =>
            ("tools/call", "relai_ui:console"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("network") =>
            ("tools/call", "relai_ui:network"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("snapshot") =>
            ("tools/call", "relai_ui:snapshot"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("screenshot") =>
            ("tools/call", "relai_ui:screenshot"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("reload") =>
            ("tools/call", "relai_ui:reload"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("interact") =>
            ("tools/call", "relai_ui:interact"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("navigate") =>
            ("tools/call", "relai_ui:navigate"),
        InstalledRequest::Call {
            tool: InstalledTool::Ui, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("start") =>
            ("tools/call", "relai_ui:start"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("status") =>
            ("tools/call", "relai_browser:status"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("start") =>
            ("tools/call", "relai_browser:start"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments,
        } if arguments.get("action").and_then(Value::as_str) == Some("tabs") =>
            ("tools/call", "relai_browser:tabs"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("open_tab") =>
            ("tools/call", "relai_browser:open_tab"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("stop") =>
            ("tools/call", "relai_browser:stop"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("close_tab") =>
            ("tools/call", "relai_browser:close_tab"),
        #[cfg(target_os = "linux")]
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("handoff") =>
            ("tools/call", "relai_browser:handoff"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("navigate") =>
            ("tools/call", "relai_browser:navigate"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("snapshot") =>
            ("tools/call", "relai_browser:snapshot"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("resume") =>
            ("tools/call", "relai_browser:resume"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("download") =>
            ("tools/call", "relai_browser:download"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("upload") =>
            ("tools/call", "relai_browser:upload"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("screenshot") =>
            ("tools/call", "relai_browser:screenshot"),
        InstalledRequest::Call {
            tool: InstalledTool::Browser, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("interact") =>
            ("tools/call", "relai_browser:interact"),
        InstalledRequest::Call { tool: InstalledTool::Compose, .. } =>
            ("tools/call", "relai_compose:default"),
        #[cfg(target_os = "linux")]
        InstalledRequest::Call { tool: InstalledTool::Desktop, arguments, .. }
            if transport == InstalledTransport::AuthenticatedHttp
                && arguments.get("action").and_then(Value::as_str) == Some("open_uri") =>
            ("tools/call", "relai_desktop:open_uri"),
        #[cfg(target_os = "linux")]
        InstalledRequest::Call { tool: InstalledTool::Desktop, arguments, .. }
            if transport == InstalledTransport::AuthenticatedHttp
                && arguments.get("action").and_then(Value::as_str) == Some("launch_application") =>
            ("tools/call", "relai_desktop:launch_application"),
        #[cfg(target_os = "linux")]
        InstalledRequest::Call { tool: InstalledTool::Desktop, arguments, .. }
            if transport == InstalledTransport::AuthenticatedHttp
                && arguments.get("action").and_then(Value::as_str) == Some("reveal_path") =>
            ("tools/call", "relai_desktop:reveal_path"),
        #[cfg(target_os = "linux")]
        InstalledRequest::Call { tool: InstalledTool::Desktop, arguments, .. }
            if transport == InstalledTransport::AuthenticatedHttp
                && arguments.get("action").and_then(Value::as_str) == Some("open_path") =>
            ("tools/call", "relai_desktop:open_path"),
        InstalledRequest::Call {
            tool: InstalledTool::Computer, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("status") =>
            ("tools/call", "relai_computer:status"),
        InstalledRequest::Call {
            tool: InstalledTool::Computer, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("batch") =>
            ("tools/call", "relai_computer:batch"),
        InstalledRequest::Call {
            tool: InstalledTool::Computer, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("displays") =>
            ("tools/call", "relai_computer:displays"),
        InstalledRequest::Call {
            tool: InstalledTool::Computer, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("stop") =>
            ("tools/call", "relai_computer:stop"),
        InstalledRequest::Call {
            tool: InstalledTool::Computer, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("approve_app") =>
            ("tools/call", "relai_computer:approve_app"),
        InstalledRequest::Call {
            tool: InstalledTool::Computer, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("revoke_app") =>
            ("tools/call", "relai_computer:revoke_app"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("diagnostics") =>
            ("tools/call", "relai_inspect:diagnostics"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("symbol") =>
            ("tools/call", "relai_inspect:symbol"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("trace") =>
            ("tools/call", "relai_inspect:trace"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("related") =>
            ("tools/call", "relai_inspect:related"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("architecture") =>
            ("tools/call", "relai_inspect:architecture"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("audit") =>
            ("tools/call", "relai_inspect:audit"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("hover") =>
            ("tools/call", "relai_inspect:hover"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("references") =>
            ("tools/call", "relai_inspect:references"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("definition") =>
            ("tools/call", "relai_inspect:definition"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("impact") =>
            ("tools/call", "relai_inspect:impact"),
        InstalledRequest::Call {
            tool: InstalledTool::Inspect, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("implementation") =>
            ("tools/call", "relai_inspect:implementation"),
        InstalledRequest::Call {
            tool: InstalledTool::Validate, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("http") =>
            ("tools/call", "relai_validate:http"),
        InstalledRequest::Call {
            tool: InstalledTool::Validate, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("checks") =>
            ("tools/call", "relai_validate:checks"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("result") =>
            ("tools/call", "relai_work:result"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("status") =>
            ("tools/call", "relai_work:status"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("begin") =>
            ("tools/call", "relai_work:begin"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("plan") =>
            ("tools/call", "relai_work:plan"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("context") =>
            ("tools/call", "relai_work:context"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("stop") =>
            ("tools/call", "relai_work:stop"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("cancel") =>
            ("tools/call", "relai_work:cancel"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("finish") =>
            ("tools/call", "relai_work:finish"),
        InstalledRequest::Call {
            tool: InstalledTool::Work, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("complete") =>
            ("tools/call", "relai_work:complete"),
        InstalledRequest::Resource { .. } => ("resources/read", "relai_read:default"),
        InstalledRequest::Call {
            tool: InstalledTool::Search,
            arguments,
            ..
        } if is_text_action(arguments) => ("tools/call", "relai_search:text"),
        InstalledRequest::Call {
            tool: InstalledTool::Search, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("semantic") =>
            ("tools/call", "relai_search:semantic"),
        InstalledRequest::Call {
            tool: InstalledTool::Exec,
            ..
        } => ("tools/call", "relai_exec:default"),
        _ => return None,
    };
    let transport = match transport {
        InstalledTransport::Stdio => "stdio",
        InstalledTransport::AuthenticatedHttp => "streamable-http",
        InstalledTransport::DeveloperLoopbackHttp | InstalledTransport::DashboardWorkStop | InstalledTransport::DashboardWorkCancel => return None,
    };
    Some(NativeReadDispatch {
        method,
        routed_binding,
        transport,
    })
}

fn write_finished(
    output: &mut impl Write,
    request_id: String,
    result: ActionResult,
    observation: Option<NativeReadDispatch>,
    started: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::frames::write_stdio_reply;
    if let (Some(observation), Ok(value)) = (observation, &result) {
        let completed = if observation.method == "resources/read" {
            value
                .get("contents")
                .and_then(Value::as_array)
                .is_some_and(|items| !items.is_empty())
        } else {
            started && value.get("ok").and_then(Value::as_bool) == Some(true)
        };
        if completed
            && !write_stdio_reply(
                output,
                &json!({
                    "version": VERSION, "requestId": request_id, "dispatchReceipt": observation
                }),
                true,
            )?
        {
            return Ok(());
        }
    }
    write_stdio_reply(output, &action_reply(request_id, result), true)?;
    Ok(())
}

/// One normal authenticated owner request per short-lived packaged child.
/// After any matched Work receipt, Rust must produce an effect-free ready
/// scope and wait for the real host queue lease before running the action.
/// No continuation goes into a freestanding request, alternate route or retry.
pub fn serve_installed_action(
    input: &mut impl BufRead,
    output: &mut impl Write,
    transport: InstalledTransport,
    dispatch: impl FnOnce(InstalledTransport, &str, InstalledRequest) -> InstalledAction,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::frames::read_stdio_frame;
    let mut bytes = Vec::new();
    if !read_stdio_frame(input, &mut bytes, true)? {
        return Ok(());
    }
    serve_frame(input, output, transport, dispatch, bytes, false)
}

#[cfg(target_os = "linux")]
mod diagnostics;
#[cfg(target_os = "linux")]
mod browser_handoff;
#[cfg(target_os = "linux")]
mod browser_resume;
#[cfg(target_os = "linux")]
mod browser_start;
#[cfg(target_os = "linux")]
mod browser_download;
#[cfg(target_os = "linux")]
mod browser_screenshot;
#[cfg(target_os = "linux")]
mod browser_interact;
#[cfg(target_os = "linux")]
mod browser_status;
#[cfg(target_os = "linux")]
mod browser_open_tab;
#[cfg(target_os = "linux")]
mod browser_close_tab;
#[cfg(target_os = "linux")]
mod browser_navigate;
#[cfg(target_os = "linux")]
mod browser_snapshot;
#[cfg(target_os = "linux")]
mod browser_upload;
#[cfg(target_os = "linux")]
mod ui_stop;
#[cfg(target_os = "linux")]
mod compose;
#[cfg(target_os = "linux")]
mod computer_batch;
#[cfg(target_os = "linux")]
mod computer_status;
#[cfg(target_os = "linux")]
mod open_uri;
#[cfg(target_os = "linux")]
mod reveal;
#[cfg(target_os = "linux")]
mod inspect_readiness;
#[cfg(target_os = "linux")]
mod inspect_impact;
#[cfg(target_os = "linux")]
mod search_semantic;
#[cfg(target_os = "linux")]
mod inspect_related;
#[cfg(target_os = "linux")]
mod inspect_architecture;
#[cfg(target_os = "linux")]
mod inspect_audit;
#[cfg(target_os = "linux")]
mod inspect_symbol;
#[cfg(target_os = "linux")]
mod inspect_trace;
#[cfg(target_os = "linux")]
mod inspect_hover;
#[cfg(target_os = "linux")]
mod inspect_references;
#[cfg(target_os = "linux")]
mod http_probe;
#[cfg(target_os = "linux")]
mod checks;
#[cfg(target_os = "linux")]
mod exec;
#[cfg(target_os = "linux")]
pub use exec::serve as serve_installed_exec;

fn commit_effect_unit(request: &InstalledRequest) -> bool {
    matches!(request, InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
        if arguments.get("action").and_then(Value::as_str) == Some("commit-command"))
}

fn push_effect_unit(request: &InstalledRequest) -> bool {
    matches!(request, InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
        if arguments.get("action").and_then(Value::as_str) == Some("push-command"))
}

fn fixed_git_observation_unit(request: &InstalledRequest) -> bool {
    matches!(request, InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
        if matches!(arguments.get("action").and_then(Value::as_str), Some("draft-diff" | "draft-ref" | "push-remotes" | "push-urls" | "push-ref")))
}

fn edit_command_unit(request: &InstalledRequest) -> bool {
    matches!(request, InstalledRequest::Call { tool: InstalledTool::Edit, arguments, .. }
        if matches!(arguments.get("action").and_then(Value::as_str),
            Some("edit-worktree" | "edit-patch-check" | "edit-patch-apply")))
}

// Exec uses the same lease, request correlation and evidence as other actions.
// Its parent reserves the three standard streams for the physical command.
// Never accept a command on a generic action pipe, or a generic request on
// that dedicated, caller-authenticated owner channel.
fn serve_frame(
    input: &mut impl BufRead,
    output: &mut impl Write,
    transport: InstalledTransport,
    dispatch: impl FnOnce(InstalledTransport, &str, InstalledRequest) -> InstalledAction,
    mut bytes: Vec<u8>,
    command_streams: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use crate::frames::{read_stdio_frame, write_stdio_reply};
    let frame = serde_json::from_slice::<Value>(&bytes)
        .ok()
        .and_then(|value| Frame::parse(&value))
        .filter(|frame| {
            // These fixed effects are for the selected Debian app's
            // authenticated HTTP owner, not npm or developer transports.
            if (commit_effect_unit(&frame.request) || fixed_git_observation_unit(&frame.request)
                || push_effect_unit(&frame.request))
                && transport != InstalledTransport::AuthenticatedHttp
            {
                return false;
            }
            if let InstalledRequest::Call { tool: InstalledTool::Desktop, arguments, .. } = &frame.request
                && (transport != InstalledTransport::AuthenticatedHttp
                    || !matches!(arguments.get("action").and_then(Value::as_str), Some("open_uri" | "open_path" | "reveal_path" | "launch_application")))
            {
                return false;
            }
            let unit = matches!(&frame.request,
                InstalledRequest::Call { tool: InstalledTool::Validate, arguments, .. }
                if arguments.get("action").and_then(Value::as_str) == Some("checks-unit"))
                || matches!(&frame.request,
                    InstalledRequest::Call { tool: InstalledTool::Publish, arguments, .. }
                    if matches!(arguments.get("action").and_then(Value::as_str), Some("push-worktree" | "commit-worktree" | "draft-pr-worktree")))
                || commit_effect_unit(&frame.request)
                || push_effect_unit(&frame.request)
                || fixed_git_observation_unit(&frame.request)
                || edit_command_unit(&frame.request);
            let exec = matches!(frame.request, InstalledRequest::Call { tool: InstalledTool::Exec, .. });
            // A local dashboard command is not an MCP principal or a general
            // tool transport. Each role selects only its admitted command.
            let local = match transport {
                InstalledTransport::DashboardWorkStop => Some("stop"),
                InstalledTransport::DashboardWorkCancel => Some("cancel"),
                _ => None,
            };
            if local.is_some() {
                return !command_streams && !frame.trace_dispatch && matches!(&frame.request,
                    InstalledRequest::Call { tool: InstalledTool::Work, arguments, .. }
                    if arguments.get("action").and_then(Value::as_str) == local);
            }
            (exec || unit) == command_streams && !(unit && frame.trace_dispatch)
        });
    let Some(frame) = frame else {
        write_stdio_reply(
            output,
            &json!({
                "version": VERSION, "ok": false, "errorCode": "INVALID_NATIVE_ACTION_FRAME"
            }),
            true,
        )?;
        return Ok(());
    };
    let observation = if frame.trace_dispatch {
        observed_read(transport, &frame.request)
    } else {
        None
    };
    #[cfg(target_os = "linux")]
    let diff = (matches!(&frame.request, InstalledRequest::Call { tool: InstalledTool::Edit, .. })
        && !edit_command_unit(&frame.request))
        || matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Changes, arguments, ..
    } if matches!(arguments.get("action").and_then(Value::as_str), Some("diff" | "restore")))
        || matches!(&frame.request, InstalledRequest::Call {
            tool: InstalledTool::Publish, arguments, ..
        } if arguments.get("action").and_then(Value::as_str) == Some("draft_pr"));
    #[cfg(target_os = "linux")]
    let checkpoint = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Changes, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("checkpoint"));
    #[cfg(target_os = "linux")]
    let push = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Publish, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("push"));
    #[cfg(target_os = "linux")]
    let commit = push || matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Publish, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("commit"));
    #[cfg(target_os = "linux")]
    let tidy_run = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Changes, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("tidy_run"));
    #[cfg(target_os = "linux")]
    let tidy_plan = tidy_run || matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Changes, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("tidy_plan"));
    let snapshot = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Snapshot, ..
    }) || matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("context")
        && arguments.get("workspace").and_then(Value::as_str).is_some_and(|alias| !alias.is_empty())
        && matches!(arguments.get("bootstrap").and_then(Value::as_str), Some("compact" | "full")));
    #[cfg(target_os = "linux")]
    let work_stop = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if matches!(arguments.get("action").and_then(Value::as_str), Some("stop" | "cancel")));
    #[cfg(target_os = "linux")]
    let work_finish = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if matches!(arguments.get("action").and_then(Value::as_str), Some("finish" | "complete")));
    #[cfg(target_os = "linux")]
    let work_context = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("context"));
    let search = matches!(&frame.request,
        InstalledRequest::Call { tool: InstalledTool::Search, arguments, .. }
            if is_text_action(arguments));
    #[cfg(target_os = "linux")]
    let ui_start = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("start"));
    #[cfg(target_os = "linux")]
    let ui_interact = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("interact"));
    #[cfg(target_os = "linux")]
    let ui_navigate = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("navigate"));
    #[cfg(target_os = "linux")]
    let ui_reload = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("reload"));
    #[cfg(target_os = "linux")]
    let ui_screenshot = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("screenshot"));
    #[cfg(target_os = "linux")]
    let ui_snapshot = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("snapshot"));
    #[cfg(target_os = "linux")]
    let ui_console = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("console"));
    #[cfg(target_os = "linux")]
    let ui_network = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("network"));
    #[cfg(target_os = "linux")]
    let ui_viewport = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("viewport"));
    #[cfg(target_os = "linux")]
    let ui_stop = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Ui, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("stop"));
    #[cfg(target_os = "linux")]
    let browser_handoff = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("handoff"));
    #[cfg(target_os = "linux")]
    let browser_open_tab = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("open_tab"));
    #[cfg(target_os = "linux")]
    let browser_resume = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("resume"));
    #[cfg(target_os = "linux")]
    let browser_start = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("start"));
    #[cfg(target_os = "linux")]
    let browser_download = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("download"));
    #[cfg(target_os = "linux")]
    let browser_screenshot = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("screenshot"));
    #[cfg(target_os = "linux")]
    let browser_interact = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("interact"));
    #[cfg(target_os = "linux")]
    let browser_status = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if matches!(arguments.get("action").and_then(Value::as_str), Some("status" | "tabs")));
    #[cfg(target_os = "linux")]
    let browser_stop = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("stop"));
    #[cfg(target_os = "linux")]
    let browser_close_tab = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("close_tab"));
    #[cfg(target_os = "linux")]
    let browser_navigate = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("navigate"));
    #[cfg(target_os = "linux")]
    let browser_snapshot = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("snapshot"));
    #[cfg(target_os = "linux")]
    let browser_upload = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Browser, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("upload"));
    #[cfg(target_os = "linux")]
    let compose = matches!(&frame.request, InstalledRequest::Call { tool: InstalledTool::Compose, .. });
    #[cfg(target_os = "linux")]
    let computer_status = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Computer, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("status"));
    #[cfg(target_os = "linux")]
    let computer_batch = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Computer, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("batch"));
    #[cfg(target_os = "linux")]
    let computer_displays = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Computer, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("displays"));
    #[cfg(target_os = "linux")]
    let computer_app = match &frame.request {
        InstalledRequest::Call { tool: InstalledTool::Computer, arguments, .. } =>
            match arguments.get("action").and_then(Value::as_str) {
                Some("approve_app") => Some(true),
                Some("revoke_app") => Some(false),
                _ => None,
            },
        _ => None,
    };
    #[cfg(target_os = "linux")]
    let computer_stop = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Computer, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("stop"));
    #[cfg(target_os = "linux")]
    let inspect_impact = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("impact"));
    #[cfg(target_os = "linux")]
    let semantic_search = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Search, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("semantic"));
    #[cfg(target_os = "linux")]
    let inspect_related = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("related"));
    #[cfg(target_os = "linux")]
    let inspect_architecture = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("architecture"));
    #[cfg(target_os = "linux")]
    let inspect_audit = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("audit"));
    #[cfg(target_os = "linux")]
    let inspect_symbol = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("symbol"));
    #[cfg(target_os = "linux")]
    let inspect_trace = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("trace"));
    #[cfg(target_os = "linux")]
    let inspect_location = match &frame.request {
        InstalledRequest::Call {tool: InstalledTool::Inspect, arguments, ..} =>
            match arguments.get("action").and_then(Value::as_str) {
                Some("hover") => Some(inspect_hover::LocationAction::Hover),
                Some("definition") => Some(inspect_hover::LocationAction::Definition),
                Some("implementation") => Some(inspect_hover::LocationAction::Implementation),
                Some("references") => Some(inspect_hover::LocationAction::References),
                _ => None,
            },
        _ => None,
    };
    #[cfg(target_os = "linux")]
    let inspect_readiness = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Inspect, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("diagnostics"));
    #[cfg(target_os = "linux")]
    let http_probe = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Validate, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("http"));
    #[cfg(target_os = "linux")]
    let checks = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Validate, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("checks"));
    let diagnostics = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Validate, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("diagnostics"));
    let process_observation = match &frame.request {
        InstalledRequest::Call { tool: InstalledTool::Process, arguments, .. } =>
            match arguments.get("action").and_then(Value::as_str) {
                Some("start") => Some(ProcessObservation::Start),
                Some("list") => Some(ProcessObservation::List),
                Some("read") => Some(ProcessObservation::Read),
                Some("write") => Some(ProcessObservation::Write),
                Some("stop") => Some(ProcessObservation::Stop),
                _ => None,
            },
        _ => None,
    };
    #[cfg(target_os = "linux")]
    let work_result = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("result"));
    #[cfg(target_os = "linux")]
    let goal_mutation_enabled = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if matches!(arguments.get("action").and_then(Value::as_str), Some("goal_pause" | "goal_stop" | "goal_resume" | "goal_update")));
    #[cfg(target_os = "linux")]
    let work_status = matches!(&frame.request, InstalledRequest::Call {
        tool: InstalledTool::Work, arguments, ..
    } if arguments.get("action").and_then(Value::as_str) == Some("status"));
    let prepared = match dispatch(transport, &frame.principal_fingerprint, frame.request) {
        InstalledAction::Complete(result) => {
            return write_finished(output, frame.request_id, result, observation, false);
        }
        InstalledAction::Ready(prepared) => Ok(prepared),
        InstalledAction::WorkScope { intent, settle } => {
            if !write_stdio_reply(
                output,
                &json!({
                    "version": VERSION, "requestId": frame.request_id, "ok": false, "workScopeIntent": intent
                }),
                true,
            )? {
                return Ok(());
            }
            if !read_stdio_frame(input, &mut bytes, true)? {
                return Ok(()); // Parent closed/cancelled before settlement.
            }
            match serde_json::from_slice::<SettlementFrame>(&bytes) {
                Ok(commit)
                    if commit.version == VERSION
                        && commit.request_id == frame.request_id
                        && commit.work_scope_ack.is_object() =>
                {
                    settle(commit.work_scope_ack)
                }
                _ => Err("NATIVE_WORK_SETTLEMENT_UNAVAILABLE"),
            }
        }
    };
    let InstalledPreparedAction { scope, execute } = match prepared {
        Ok(prepared) => prepared,
        Err(code) => {
            write_stdio_reply(output, &action_reply(frame.request_id, Err(code)), true)?;
            return Ok(());
        }
    };
    if !write_stdio_reply(
        output,
        &json!({
            "version": VERSION, "requestId": frame.request_id, "ready": scope
        }),
        true,
    )? {
        return Ok(());
    }
    if !read_stdio_frame(input, &mut bytes, true)? {
        return Ok(()); // The real host lease was cancelled before the effect.
    }
    let run = serde_json::from_slice::<RunFrame>(&bytes).ok().filter(|run| {
        run.version == VERSION && run.request_id == frame.request_id && run.run_admitted
            && run.snapshot_progress.as_ref().is_none_or(|value| snapshot && value.len() <= 512 * 1024)
    });
    let valid_run = run.is_some();
    let mut channel = HostChannel {
        input,
        process_observation,
        diagnostics,
        #[cfg(target_os = "linux")]
        ui_console,
        #[cfg(target_os = "linux")]
        ui_network,
        #[cfg(target_os = "linux")]
        ui_start,
        #[cfg(target_os = "linux")]
        ui_interact,
        #[cfg(target_os = "linux")]
        ui_navigate,
        #[cfg(target_os = "linux")]
        ui_reload,
        #[cfg(target_os = "linux")]
        ui_screenshot,
        #[cfg(target_os = "linux")]
        ui_snapshot,
        #[cfg(target_os = "linux")]
        ui_viewport,
        #[cfg(target_os = "linux")]
        ui_stop,
        #[cfg(target_os = "linux")]
        browser_handoff,
        #[cfg(target_os = "linux")]
        browser_resume,
        #[cfg(target_os = "linux")]
        browser_start,
        #[cfg(target_os = "linux")]
        browser_download,
        #[cfg(target_os = "linux")]
        browser_screenshot,
        #[cfg(target_os = "linux")]
        browser_interact,
        #[cfg(target_os = "linux")]
        browser_status,
        #[cfg(target_os = "linux")]
        browser_open_tab,
        #[cfg(target_os = "linux")]
        browser_stop,
        #[cfg(target_os = "linux")]
        browser_close_tab,
        #[cfg(target_os = "linux")]
        browser_navigate,
        #[cfg(target_os = "linux")]
        browser_snapshot,
        #[cfg(target_os = "linux")]
        browser_upload,
        #[cfg(target_os = "linux")]
        compose,
        #[cfg(target_os = "linux")]
        computer_status,
        #[cfg(target_os = "linux")]
        computer_batch,
        #[cfg(target_os = "linux")]
        computer_displays,
        #[cfg(target_os = "linux")]
        computer_app,
        #[cfg(target_os = "linux")]
        computer_stop,
        #[cfg(target_os = "linux")]
        work_stop,
        #[cfg(target_os = "linux")]
        work_finish,
        #[cfg(target_os = "linux")]
        work_context,
        #[cfg(target_os = "linux")]
        inspect_readiness,
        #[cfg(target_os = "linux")]
        inspect_impact,
        #[cfg(target_os = "linux")]
        semantic_search,
        #[cfg(target_os = "linux")]
        inspect_related,
        #[cfg(target_os = "linux")]
        inspect_architecture,
        #[cfg(target_os = "linux")]
        inspect_audit,
        #[cfg(target_os = "linux")]
        inspect_symbol,
        #[cfg(target_os = "linux")]
        inspect_trace,
        #[cfg(target_os = "linux")]
        inspect_location,
        #[cfg(target_os = "linux")]
        http_probe,
        #[cfg(target_os = "linux")]
        checks,
        #[cfg(target_os = "linux")]
        work_result,
        #[cfg(target_os = "linux")]
        checkpoint,
        #[cfg(target_os = "linux")]
        diff,
        #[cfg(target_os = "linux")]
        work_status,
        #[cfg(target_os = "linux")]
        goal_mutation_enabled,
        #[cfg(target_os = "linux")]
        tidy_plan,
        #[cfg(target_os = "linux")]
        tidy_run,
        #[cfg(target_os = "linux")]
        commit,
        #[cfg(target_os = "linux")]
        push,
        output,
        request_id: &frame.request_id,
        search,
        started: false,
        snapshot,
        snapshot_progress: run.and_then(|run| run.snapshot_progress),
        sequence: 0,
    };
    let result = if valid_run {
        execute(&frame.request_id, &mut channel)
    } else {
        Err("NATIVE_ACTION_LEASE_UNAVAILABLE")
    };
    let started = channel.started;
    let result = match result {
        // Success is not a valid observation unless the canonical action
        // called EffectStarted just before entering its actual body.
        Ok(value) if !started && !pre_effect_refusal(&value) => Err("NATIVE_ACTION_UNAVAILABLE"),
        result => result,
    };
    write_finished(output, frame.request_id, result, observation, started)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn request() -> Value {
        json!({
            "version": VERSION,
            "requestId":"208cb257-3619-40ef-8a33-506ffd421746",
            "principalFingerprint":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            "request":{
                "method":"tools/call","tool":"relai_read",
                "arguments":{"workspace":"p","paths":["notes.txt"]}
            }
        })
    }

    #[test]
    fn obsolete_private_snapshot_bootstrap_is_rejected_even_without_tracing() {
        let mut input = request();
        input["request"]["snapshotBootstrap"] = json!(true);
        assert!(Frame::parse(&input).is_none());
        input["request"]["tool"] = json!("relai_snapshot");
        input["request"]["arguments"] = json!({"workspace":"p","includeFiles":true});
        assert!(Frame::parse(&input).is_none());
        input["traceDispatch"] = json!(true);
        assert!(Frame::parse(&input).is_none());
    }

    #[test]
    fn worktree_unit_has_no_public_route_or_dispatch_frame() {
        for (tool, action) in [
            ("relai_publish", "push-worktree"),
            ("relai_publish", "commit-worktree"),
            ("relai_publish", "commit-command"),
            ("relai_publish", "draft-pr-worktree"),
            ("relai_edit", "edit-worktree"),
            ("relai_edit", "edit-patch-check"),
            ("relai_edit", "edit-patch-apply"),
        ] {
            for (stream, trace) in [(false, false), (false, true), (true, true)] {
                let mut frame = request();
                frame["request"]["tool"] = json!(tool);
                frame["request"]["arguments"] = json!({"action":action});
                frame["traceDispatch"] = json!(trace);
                let mut output = Vec::new();
                serve_frame(
                    &mut Cursor::new(Vec::new()),
                    &mut output,
                    InstalledTransport::Stdio,
                    |_, _, _| panic!("a private worktree guest cannot be a public dispatch"),
                    serde_json::to_vec(&frame).unwrap(),
                    stream,
                )
                .unwrap();
                let refusal: Value = serde_json::from_slice(&output).unwrap();
                assert_eq!(refusal["errorCode"], "INVALID_NATIVE_ACTION_FRAME");
            }
        }
    }

    #[test]
    fn commit_effect_guest_requires_authenticated_http_command_stream() {
        for transport in [
            InstalledTransport::Stdio,
            InstalledTransport::DeveloperLoopbackHttp,
            InstalledTransport::AuthenticatedHttp,
        ] {
            let mut frame = request();
            frame["request"]["tool"] = json!("relai_publish");
            frame["request"]["arguments"] = json!({"action":"commit-command"});
            let mut output = Vec::new();
            serve_frame(
                &mut Cursor::new(Vec::new()),
                &mut output,
                transport,
                |role, _, request| {
                    assert_eq!(role, InstalledTransport::AuthenticatedHttp);
                    assert!(commit_effect_unit(&request));
                    InstalledAction::Complete(Err("PUBLISH_COMMIT_FIXTURE_ONLY"))
                },
                serde_json::to_vec(&frame).unwrap(),
                true,
            )
            .unwrap();
            let refusal: Value = serde_json::from_slice(&output).unwrap();
            let expected = if transport == InstalledTransport::AuthenticatedHttp {
                "PUBLISH_COMMIT_FIXTURE_ONLY"
            } else {
                "INVALID_NATIVE_ACTION_FRAME"
            };
            assert_eq!(refusal["errorCode"], expected);
        }
    }

    #[test]
    fn push_effect_requires_authenticated_private_command_stream() {
        for transport in [
            InstalledTransport::Stdio,
            InstalledTransport::DeveloperLoopbackHttp,
            InstalledTransport::AuthenticatedHttp,
        ] {
            for is_stream in [false, true] {
                let mut frame = request();
                frame["request"]["tool"] = json!("relai_publish");
                frame["request"]["arguments"] = json!({"action":"push-command"});
                let mut output = Vec::new();
                serve_frame(
                    &mut Cursor::new(Vec::new()),
                    &mut output,
                    transport,
                    |role, _, request| {
                        assert_eq!(role, InstalledTransport::AuthenticatedHttp);
                        assert!(push_effect_unit(&request));
                        InstalledAction::Complete(Err("INERT_PUSH_FIXTURE_ONLY"))
                    },
                    serde_json::to_vec(&frame).unwrap(),
                    is_stream,
                )
                .unwrap();
                let refusal: Value = serde_json::from_slice(&output).unwrap();
                assert_eq!(
                    refusal["errorCode"],
                    if is_stream && transport == InstalledTransport::AuthenticatedHttp {
                        "INERT_PUSH_FIXTURE_ONLY"
                    } else {
                        "INVALID_NATIVE_ACTION_FRAME"
                    }
                );
            }
        }
    }

    #[test]
    fn git_observations_require_authenticated_http_command_stream() {
        for action in ["draft-diff", "draft-ref", "push-remotes", "push-urls", "push-ref"] {
            for transport in [
                InstalledTransport::Stdio,
                InstalledTransport::DeveloperLoopbackHttp,
                InstalledTransport::AuthenticatedHttp,
            ] {
                let mut frame = request();
                frame["request"]["tool"] = json!("relai_publish");
                frame["request"]["arguments"] = json!({"action":action});
                let mut output = Vec::new();
                serve_frame(
                    &mut Cursor::new(Vec::new()),
                    &mut output,
                    transport,
                    |role, _, request| {
                        assert_eq!(role, InstalledTransport::AuthenticatedHttp);
                        assert!(fixed_git_observation_unit(&request));
                        InstalledAction::Complete(Err("GIT_OBSERVATION_FIXTURE_ONLY"))
                    },
                    serde_json::to_vec(&frame).unwrap(),
                    true,
                )
                .unwrap();
                let refusal: Value = serde_json::from_slice(&output).unwrap();
                let expected = if transport == InstalledTransport::AuthenticatedHttp {
                    "GIT_OBSERVATION_FIXTURE_ONLY"
                } else {
                    "INVALID_NATIVE_ACTION_FRAME"
                };
                assert_eq!(refusal["errorCode"], expected);
            }
        }
    }

    #[test]
    fn command_streams_and_generic_actions_are_disjoint() {
        for command_streams in [false, true] {
            let mut frame = request();
            if !command_streams {
                frame["request"]["tool"] = json!("relai_exec");
            }
            let mut output = Vec::new();
            serve_frame(
                &mut Cursor::new(Vec::new()),
                &mut output,
                InstalledTransport::Stdio,
                |_, _, _| panic!("wrong channel must fail before dispatch"),
                serde_json::to_vec(&frame).unwrap(),
                command_streams,
            )
            .unwrap();
            let refusal: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(refusal["errorCode"], "INVALID_NATIVE_ACTION_FRAME");
        }
    }

    #[test]
    fn sends_one_public_selection_through_the_parents_fixed_transport() {
        let data = format!("{}\n{}\n", request(), request());
        let mut out = Vec::new();
        serve_installed_action(
            &mut Cursor::new(data),
            &mut out,
            InstalledTransport::AuthenticatedHttp,
            |role, principal, req| {
                assert!(role.connector());
                assert_eq!(principal.len(), 43);
                assert!(matches!(
                    req,
                    InstalledRequest::Call { tool: InstalledTool::Read, arguments, .. }
                    if arguments["paths"] == json!(["notes.txt"])
                ));
                InstalledAction::Complete(Ok(json!({"ok":true})))
            },
        )
        .unwrap();
        let reply: Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(reply["requestId"], request()["requestId"]);
        assert_eq!(reply["value"], json!({"ok": true}));
    }

    #[test]
    fn dispatch_observation_requires_the_actual_effect_and_a_private_opt_in() {
        for (trace, permit) in [(true, true), (false, true), (true, false)] {
            let mut frame = request();
            if trace {
                frame["traceDispatch"] = json!(true);
            }
            let id = frame["requestId"].clone();
            let run = json!({"version": VERSION, "requestId": id, "runAdmitted": permit});
            let mut out = Vec::new();
            serve_installed_action(
                &mut Cursor::new(format!("{frame}\n{run}\n")),
                &mut out,
                InstalledTransport::Stdio,
                |_, _, _| {
                    InstalledAction::Ready(InstalledPreparedAction {
                        scope: InstalledPreparedScope {
                            workspace_alias: "test".into(),
                            work_id: None,
                            work_phase: WorkPhase::Independent,
                            clear_revision: None,
                        },
                        execute: Box::new(|request_id, started| {
                            assert_eq!(request_id, "208cb257-3619-40ef-8a33-506ffd421746");
                            started.started()?;
                            Ok(json!({"ok": true, "items": ["test file bytes"]}))
                        }),
                    })
                },
            )
            .unwrap();
            let frames: Vec<Value> = out
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice(line).unwrap())
                .collect();
            let witness = frames
                .iter()
                .find(|value| value.get("dispatchReceipt").is_some());
            assert_eq!(witness.is_some(), trace && permit);
            assert_eq!(frames.last().unwrap()["ok"], permit);
            if let Some(witness) = witness {
                assert_eq!(
                    *witness,
                    json!({"version": VERSION, "requestId":id, "dispatchReceipt":{
                        "method": "tools/call", "transport":"stdio", "routedBinding":"relai_read:default"
                    }})
                );
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn desktop_launch_witness_requires_exact_http_action_and_matching_go() {
        for action in ["open_uri", "reveal_path", "open_path", "launch_application"] {
            for (allowed, matching) in [(true, true), (true, false), (false, true), (false, false)] {
                let mut frame = request();
                frame["traceDispatch"] = json!(true);
                frame["request"] = json!({"method":"tools/call","tool":"relai_desktop",
                    "arguments":{"action":action,"workspace":"p"}});
                let role = if allowed { InstalledTransport::AuthenticatedHttp } else { InstalledTransport::Stdio };
                let run = json!({"version":VERSION,"requestId":if matching {frame["requestId"].clone()} else {
                    json!("508cb257-3619-40ef-8a33-506ffd421746") }, "runAdmitted":true});
                let seen = std::rc::Rc::new(std::cell::Cell::new(0));
                let mut out = Vec::new();
                serve_installed_action(&mut Cursor::new(format!("{frame}\n{run}\n")), &mut out, role, |_, _, _| {
                    let seen = seen.clone();
                    InstalledAction::Ready(InstalledPreparedAction {
                        scope: InstalledPreparedScope {workspace_alias:"p".into(),work_id:None,work_phase:WorkPhase::Host,clear_revision:None},
                        execute: Box::new(move |_, started| {
                            seen.set(seen.get() + 1);
                            started.started()?;
                            Ok(json!({"ok":true}))
                        }),
                    })
                }).unwrap();
                let output = String::from_utf8(out).unwrap();
                assert_eq!(seen.get(), u8::from(allowed && matching));
                assert_eq!(output.matches(&format!("relai_desktop:{action}")).count(), usize::from(allowed && matching));
            }
        }
    }

    #[test]
    fn completed_artifact_redemption_observes_the_distinct_method_without_uri_or_bytes() {
        for transport in [
            InstalledTransport::AuthenticatedHttp,
            InstalledTransport::DeveloperLoopbackHttp,
        ] {
            let mut frame = request();
            frame["traceDispatch"] = json!(true);
            frame["request"] =
                json!({"method":"resources/read","uri":"relai://artifact/test-token"});
            let id = frame["requestId"].clone();
            let mut out = Vec::new();
            serve_installed_action(
                &mut Cursor::new(format!("{frame}\n")),
                &mut out,
                transport,
                |_, _, request| {
                    assert!(matches!(request, InstalledRequest::Resource { .. }));
                    InstalledAction::Complete(Ok(json!({"contents":[{"blob":"inert fixture"}]})))
                },
            )
            .unwrap();
            let frames: Vec<Value> = out
                .split(|byte| *byte == b'\n')
                .filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice(line).unwrap())
                .collect();
            let witness = frames
                .iter()
                .find(|value| value.get("dispatchReceipt").is_some());
            assert_eq!(
                witness.is_some(),
                transport == InstalledTransport::AuthenticatedHttp
            );
            assert_eq!(frames.last().unwrap()["ok"], true);
            if let Some(witness) = witness {
                assert_eq!(
                    *witness,
                    json!({"version": VERSION, "requestId":id, "dispatchReceipt":{
                        "method":"resources/read", "transport":"streamable-http", "routedBinding":"relai_read:default"
                    }})
                );
            }
        }
    }

    #[test]
    fn refuses_a_wire_role_profile_or_unframed_tail() {
        for (key, value) in [
            ("version", json!(1)),
            ("transport", json!("stdio")),
            ("profile", json!("/tmp/other")),
            ("workspaces", json!(["*"])),
            ("traceDispatch", json!("not a private boolean")),
        ] {
            let mut frame = request();
            frame[key] = value;
            let mut output = Vec::new();
            serve_installed_action(
                &mut Cursor::new(format!("{frame}\n")),
                &mut output,
                InstalledTransport::Stdio,
                |_, _, _| panic!("an invalid frame reached an action"),
            )
            .unwrap();
            let response: Value = serde_json::from_slice(&output).unwrap();
            assert_eq!(response["errorCode"], "INVALID_NATIVE_ACTION_FRAME");
        }
        let mut output = Vec::new();
        serve_installed_action(
            &mut Cursor::new(request().to_string()),
            &mut output,
            InstalledTransport::Stdio,
            |_, _, _| panic!("an incomplete frame reached an action"),
        )
        .unwrap();
        assert!(output.is_empty());
    }
    #[test]
    fn work_ack_and_real_queue_permit_are_independently_required() {
        use std::cell::Cell;

        for (matching_ack, matching_run) in [(true, true), (true, false), (false, true)] {
            let request = request();
            let id = request["requestId"].as_str().unwrap();
            let ack = json!({"version": VERSION, "requestId": if matching_ack { id } else { "unrelated" },
                "workScopeAck": {"updatedAtMs": 9}});
            let run = json!({"version":VERSION, "requestId":if matching_run { id } else { "unrelated" },
                "runAdmitted":true});
            let input = format!("{request}\n{ack}\n{run}\n");
            let dispatched = std::rc::Rc::new(Cell::new(false));
            let called = std::rc::Rc::clone(&dispatched);
            let mut output = Vec::new();
            serve_installed_action(
                &mut Cursor::new(input),
                &mut output,
                InstalledTransport::Stdio,
                move |_, _, _| InstalledAction::WorkScope {
                    intent: json!({"clearRevision": 3, "updatedAtMs": 8}),
                    settle: Box::new(move |receipt| {
                        assert_eq!(receipt["updatedAtMs"], 9);
                        Ok(InstalledPreparedAction {
                            scope: InstalledPreparedScope {
                                workspace_alias: "p".into(),
                                work_id: Some("work".into()),
                                work_phase: WorkPhase::Active,
                                clear_revision: Some(3),
                            },
                            execute: Box::new(move |request_id, started| {
                                assert_eq!(request_id, "208cb257-3619-40ef-8a33-506ffd421746");
                                started.started()?;
                                called.set(true);
                                Ok(json!({"items": ["private result"]}))
                            }),
                        })
                    }),
                },
            )
            .unwrap();
            let responses: Vec<Value> = std::str::from_utf8(&output)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(responses[0]["workScopeIntent"]["updatedAtMs"], 8);
            assert!(!responses[0].to_string().contains("private result"));
            assert_eq!(dispatched.get(), matching_ack && matching_run);
            if matching_ack && matching_run {
                assert_eq!(responses.len(), 4);
                assert_eq!(responses[1]["ready"]["workspaceAlias"], "p");
                assert_eq!(responses[2]["running"], true);
                assert_eq!(responses[3]["value"]["items"][0], "private result");
            } else if matching_ack {
                assert_eq!(responses.len(), 3);
                assert_eq!(responses[2]["errorCode"], "NATIVE_ACTION_LEASE_UNAVAILABLE");
            } else {
                assert_eq!(responses.len(), 2);
                assert_eq!(
                    responses[1]["errorCode"],
                    "NATIVE_WORK_SETTLEMENT_UNAVAILABLE"
                );
            }
        }
    }
    #[test]
    fn prepared_denial_never_claims_started_and_unmarked_success_is_refused() {
        for denial in [true, false] {
            let request = request();
            let run =
                json!({"version":VERSION,"requestId":request["requestId"],"runAdmitted":true});
            let mut output = Vec::new();
            serve_installed_action(
                &mut Cursor::new(format!("{request}\n{run}\n")), &mut output, InstalledTransport::Stdio,
                move |_, _, _| InstalledAction::Ready(InstalledPreparedAction {
                    scope: InstalledPreparedScope {
                        workspace_alias:"p".to_owned(), work_id:None,
                        work_phase:WorkPhase::Independent, clear_revision:None,
                    },
                    execute: Box::new(move |_, _| Ok(if denial {
                        json!({"ok":false,"errorCode":"WORK_LOST","error":"The Work scope was revoked."})
                    } else {
                        json!({"ok":true,"items":["never disclose"]})
                    })),
                }),
            ).unwrap();
            let output = std::str::from_utf8(&output).unwrap();
            assert!(!output.contains("running"));
            assert!(!output.contains("never disclose"));
            let rows: Vec<Value> = output
                .lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(rows.len(), 2);
            if denial {
                assert_eq!(rows[1]["value"]["errorCode"], "WORK_LOST");
            } else {
                assert_eq!(rows[1]["errorCode"], "NATIVE_ACTION_UNAVAILABLE");
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn tidy_plan_requires_exact_work_turn_and_one_final_journal_ack() {
        let id = "208cb257-3619-40ef-8a33-506ffd421746";
        let response = |seq| format!("{}\n",json!({"version":VERSION,"requestId":id,"sequence":seq,"tidyFacts":{}}));
        let good = format!("{}{}{}",response(1),response(2),response(3));
        for (action, data, expected) in [
            ("tidy_plan", good.clone(), true),
            ("tidy_run", good.clone(), false),
            ("diff", good.clone(), false),
            ("checkpoint", good.clone(), false),
            ("tidy_plan", good.replace(id,"other"), false),
            ("tidy_plan", good.replace("tidyFacts","diffFacts"), false),
            ("tidy_plan", format!("{}{}",response(1),response(1)), false),
            ("tidy_plan", good.trim_end().to_owned(), false),
            ("tidy_plan", format!("{good}{}",response(3)), false),
        ] {
            let mut frame=request();
            frame["traceDispatch"]=json!(true);
            frame["request"]=json!({"method":"tools/call","tool":"relai_changes",
                "arguments":{"workspace":"p","work_id":"w","action":action}});
            let go=json!({"version":VERSION,"requestId":id,"runAdmitted":true});
            let mut out=Vec::new();
            serve_installed_action(&mut Cursor::new(format!("{frame}\n{go}\n{data}")),
                &mut out,InstalledTransport::AuthenticatedHttp,|_,_,_|InstalledAction::Ready(InstalledPreparedAction{
                    scope:InstalledPreparedScope{workspace_alias:"p".into(),work_id:Some("w".into()),
                        work_phase:WorkPhase::Active,clear_revision:Some(1)},
                    execute:Box::new(|_,channel|{
                        assert!(channel.tidy_probe(json!({"step":"inventory"})).is_err());
                        channel.started()?;
                        assert!(channel.tidy_probe(json!({"step":"journal"})).is_err());
                        channel.tidy_probe(json!({"step":"inventory"}))?;
                        channel.tidy_probe(json!({"step":"labels"}))?;
                        channel.tidy_probe(json!({"step":"journal"}))?;
                        assert!(channel.tidy_probe(json!({"step":"journal"})).is_err());
                        Ok(json!({"ok":true}))
                    }),
                })).unwrap();
            let frames=out.split(|b|*b==b'\n').filter(|line|!line.is_empty())
                .map(|line|serde_json::from_slice::<Value>(line).unwrap()).collect::<Vec<_>>();
            assert_eq!(frames.last().unwrap()["ok"],expected);
            let receipts=frames.iter().filter_map(|f|f.get("dispatchReceipt")).collect::<Vec<_>>();
            assert_eq!(receipts.len(),usize::from(expected));
            if expected {
                assert_eq!(receipts[0]["routedBinding"],"relai_changes:tidy_plan");
                assert_eq!(frames.iter().filter(|f| f.get("tidyProbe").is_some()).count(),3);
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn diff_observations_require_go_matching_channel_sequence_and_final_eof() {
        let id = "208cb257-3619-40ef-8a33-506ffd421746";
        let response = |seq| format!("{}\n",json!({"version":VERSION,"requestId":id,"sequence":seq,"diffFacts":[]}));
        let good = format!("{}{}",response(1),response(2));
        for (action, data, expected) in [
            ("diff", good.clone(), true),
            ("replay", good.clone(), false),
            ("checkpoint", good.clone(), false),
            ("diff", good.replace(id,"other"), false),
            ("diff", format!("{}{}",response(1),response(1)), false),
            ("diff", good.trim_end().to_owned(), false),
            ("diff", format!("{good}{}",response(3)), false),
        ] {
            let mut frame=request();
            frame["traceDispatch"]=json!(true);
            frame["request"]=json!({"method":"tools/call","tool":"relai_changes",
                "arguments":{"workspace":"p","action":action}});
            let go=json!({"version":VERSION,"requestId":id,"runAdmitted":true});
            let mut out=Vec::new();
            serve_installed_action(&mut Cursor::new(format!("{frame}\n{go}\n{data}")),
                &mut out,InstalledTransport::AuthenticatedHttp,|_,_,_|InstalledAction::Ready(InstalledPreparedAction{
                    scope:InstalledPreparedScope{workspace_alias:"p".into(),work_id:None,
                        work_phase:WorkPhase::Independent,clear_revision:None},
                    execute:Box::new(|_,channel|{
                        assert!(channel.diff_probe(json!({"step":"status"})).is_err());
                        channel.started()?;
                        channel.diff_probe(json!({"step":"status"}))?;
                        channel.diff_probe(json!({"step":"summaries"}))?;
                        assert!(channel.diff_probe(json!({"step":"summaries"})).is_err());
                        Ok(json!({"ok":true}))
                    }),
                })).unwrap();
            let frames=out.split(|b|*b==b'\n').filter(|line|!line.is_empty())
                .map(|line|serde_json::from_slice::<Value>(line).unwrap()).collect::<Vec<_>>();
            assert_eq!(frames.last().unwrap()["ok"],expected);
            let receipts=frames.iter().filter_map(|f|f.get("dispatchReceipt")).collect::<Vec<_>>();
            assert_eq!(receipts.len(),usize::from(expected));
            if expected { assert_eq!(receipts[0]["routedBinding"],"relai_changes:diff"); }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn checkpoint_has_one_correlated_diff_observation_only_after_go() {
        let id = "208cb257-3619-40ef-8a33-506ffd421746";
        let turn = json!({"version":VERSION,"requestId":id,"checkpointReview":{"ok":true}});
        for (action, data, expected) in [
            ("checkpoint", format!("{turn}\n"), true),
            ("replay", format!("{turn}\n"), false),
            ("checkpoint", format!("{turn}\n{turn}\n"), false),
            ("checkpoint", format!("{turn}"), false),
            ("checkpoint", format!("{turn}\n").replace(id, "other"), false),
        ] {
            let mut frame = request();
            frame["traceDispatch"] = json!(true);
            frame["request"] = json!({"method":"tools/call","tool":"relai_changes",
                "arguments":{"workspace":"p","action":action}});
            let go = json!({"version":VERSION,"requestId":id,"runAdmitted":true});
            let mut out = Vec::new();
            serve_installed_action(
                &mut Cursor::new(format!("{frame}\n{go}\n{data}")),
                &mut out,
                InstalledTransport::AuthenticatedHttp,
                |_, _, _| InstalledAction::Ready(InstalledPreparedAction {
                    scope: InstalledPreparedScope {
                        workspace_alias: "p".into(),
                        work_id: None,
                        work_phase: WorkPhase::Independent,
                        clear_revision: None,
                    },
                    execute: Box::new(|_, channel| {
                        assert!(channel.checkpoint_review("p", "/project", None, "workspace").is_err());
                        channel.started()?;
                        let body = channel.checkpoint_review("p", "/project", None, "workspace")?;
                        assert_eq!(body, r#"{"ok":true}"#);
                        assert!(channel.checkpoint_review("p", "/project", None, "workspace").is_err());
                        Ok(json!({"ok":true}))
                    }),
                }),
            ).unwrap();
            let frames = out.split(|b| *b == b'\n').filter(|line| !line.is_empty())
                .map(|line| serde_json::from_slice::<Value>(line).unwrap()).collect::<Vec<_>>();
            assert_eq!(frames.last().unwrap()["ok"], expected);
            assert_eq!(frames.iter().filter(|f| f.get("checkpointReview").is_some()).count(),
                       usize::from(action == "checkpoint"));
            let receipts = frames.iter().filter_map(|f| f.get("dispatchReceipt")).collect::<Vec<_>>();
            assert_eq!(receipts.len(), usize::from(expected));
            if expected {
                assert_eq!(receipts[0]["routedBinding"], "relai_changes:checkpoint");
            }
        }
    }

    #[test]
    fn search_metadata_is_post_go_single_request_and_never_semantic() {
        let request_id = "208cb257-3619-40ef-8a33-506ffd421746";
        for (role, action, id, seq, expected) in [
            (InstalledTransport::Stdio, "text", request_id, 1, true),
            (
                InstalledTransport::AuthenticatedHttp,
                "text",
                request_id,
                1,
                true,
            ),
            (InstalledTransport::Stdio, "text", "other", 1, false),
            (InstalledTransport::Stdio, "text", request_id, 2, false),
            (InstalledTransport::Stdio, "semantic", request_id, 1, false),
        ] {
            let mut frame = request();
            frame["traceDispatch"] = json!(true);
            frame["request"] = json!({"method":"tools/call","tool":"relai_search",
                "arguments":{"workspace":"test","action":action,"pattern":"marker"}});
            let go = json!({"version":VERSION,"requestId":request_id,"runAdmitted":true});
            let hints = json!({"version":VERSION,"requestId":id,"sequence":seq,
                "searchHints":{"masks":[0],"reads":[],"scores":[]}});
            let mut out = Vec::new();
            serve_installed_action(
                &mut Cursor::new(format!("{frame}\n{go}\n{hints}\n")),
                &mut out,
                role,
                |_, _, _| {
                    InstalledAction::Ready(InstalledPreparedAction {
                        scope: InstalledPreparedScope {
                            workspace_alias: "test".into(),
                            work_id: None,
                            work_phase: WorkPhase::Independent,
                            clear_revision: None,
                        },
                        execute: Box::new(|_, channel| {
                            let labels = ["visible.txt".to_owned()];
                            assert!(channel.search_hints(&labels, &[], true).is_err());
                            channel.started()?;
                            let metadata = channel.search_hints(&labels, &[], true)?;
                            assert_eq!(metadata["masks"], json!([0]));
                            Ok(json!({"ok":true}))
                        }),
                    })
                },
            )
            .unwrap();
            let frames = out
                .split(|b| *b == b'\n')
                .filter(|b| !b.is_empty())
                .map(|line| serde_json::from_slice::<Value>(line).unwrap())
                .collect::<Vec<_>>();
            assert_eq!(frames.last().unwrap()["ok"], expected);
            assert_eq!(
                frames
                    .iter()
                    .filter(|f| f.get("searchHints").is_some())
                    .count(),
                usize::from(action == "text")
            );
            let receipts = frames
                .iter()
                .filter_map(|f| f.get("dispatchReceipt"))
                .collect::<Vec<_>>();
            assert_eq!(receipts.len(), usize::from(expected));
            if expected {
                assert_eq!(
                    receipts[0],
                    &json!({"method":"tools/call","routedBinding":"relai_search:text",
                    "transport":if role==InstalledTransport::Stdio {"stdio"} else {"streamable-http"}})
                );
            }
        }
    }
}
