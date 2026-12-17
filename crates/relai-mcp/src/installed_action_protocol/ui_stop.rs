//! Execute one UI effect on the existing authenticated browser registry. The service retains the opaque
//! browser/session and the shared task-cleanup promise.
use super::{
    ActionResult, InstalledAction, InstalledPreparedAction, InstalledPreparedScope, VERSION,
    WorkPhase,
};
use crate::{frames::write_stdio_reply, live_read::LiveReadProfile};
use relai_config_domain::config::trim;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeSet,
    io::{BufRead, Read, Write},
};

const DENIED: &str = "NATIVE_UI_STOP_UNAVAILABLE";
const MAX_FRAME: u64 = 4096;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Scope {
    action: String,
    workspace: String,
    #[serde(rename = "work_id")]
    work: Option<String>,
    clear_revision: Option<u64>,
}

const RESIZE_DENIED: &str = "NATIVE_UI_VIEWPORT_UNAVAILABLE";
const INVALID: &str = "INVALID_TOOL_ARGUMENTS";
const SNAPSHOT_DENIED: &str = "NATIVE_UI_SNAPSHOT_UNAVAILABLE";
const SCREENSHOT_DENIED: &str = "NATIVE_UI_SCREENSHOT_UNAVAILABLE";
const MAX_SCREENSHOT_BYTES: u32 = 4 * 1024 * 1024;
const RELOAD_DENIED: &str = "NATIVE_UI_RELOAD_UNAVAILABLE";
const START_DENIED: &str = "NATIVE_UI_START_UNAVAILABLE";
const CONSOLE_DENIED: &str = "NATIVE_UI_CONSOLE_UNAVAILABLE";
const NETWORK_DENIED: &str = "NATIVE_UI_NETWORK_UNAVAILABLE";
const INTERACT_DENIED: &str = "NATIVE_UI_INTERACT_UNAVAILABLE";
const NAVIGATE_DENIED: &str = "NATIVE_UI_NAVIGATE_UNAVAILABLE";
const MAX_SNAPSHOT_UNITS: u32 = 64 * 1024;

pub(super) fn ui_timeout(args: &mut Map<String, Value>) -> Result<u64, &'static str> {
    match args.remove("timeoutMs").ok_or(INVALID)? {
        Value::Null => Ok(10_000),
        value => value
            .as_f64()
            .filter(|number| number.is_finite())
            .map(|number| number.floor().clamp(100.0, 30_000.0) as u64)
            .ok_or(INVALID),
    }
}

// Public viewport dimensions are bounded numbers, not just integers.
// Keep the established positive fractional floor; do not forward raw args.
fn viewport(args: &mut Map<String, Value>) -> Result<[u16; 2], &'static str> {
    let mut take = |key: &str, min: u16, max: u16| {
        args.remove(key)
            .and_then(|v| v.as_f64())
            .filter(|n| (f64::from(min)..=f64::from(max)).contains(n))
            .map(|n| n.floor() as u16)
            .ok_or(INVALID)
    };
    Ok([take("width", 320, 3840)?, take("height", 240, 2160)?])
}

// The host keeps the admitted origin and exact normalized loopback port
// set. Only its bounded cardinality and scalar launch inputs cross the wire.
struct StartIntent {
    size: [u16; 2],
    timeout: u64,
    headless: bool,
}

pub(super) fn start_dimension(
    args: &mut Map<String, Value>,
    key: &str,
    min: u16,
    max: u16,
    default: u16,
) -> Result<u16, &'static str> {
    match args.remove(key).ok_or(INVALID)? {
        Value::Null => Ok(default),
        value => value
            .as_f64()
            .filter(|number| number.is_finite())
            .map(|number| number.floor().clamp(f64::from(min), f64::from(max)) as u16)
            .ok_or(INVALID),
    }
}

fn start_intent(args: &mut Map<String, Value>) -> Result<StartIntent, &'static str> {
    if !args.remove("allowedPortCount").and_then(|v| v.as_u64())
        .is_some_and(|count| (1..=10).contains(&count))
    {
        return Err(INVALID);
    }
    let width = start_dimension(args, "width", 320, 3840, 1440)?;
    let height = start_dimension(args, "height", 240, 2160, 900)?;
    let timeout = ui_timeout(args)?;
    let headless = args.remove("headless").and_then(|v| v.as_bool()).ok_or(INVALID)?;
    Ok(StartIntent { size: [width, height], timeout, headless })
}

impl LiveReadProfile {
    pub fn prepare_installed_ui(
        self,
        mut args: Map<String, Value>,
        principal: &str,
        aliases: BTreeSet<String>,
    ) -> Result<InstalledAction, &'static str> {
        let start = if args.get("action").and_then(Value::as_str) == Some("start") {
            Some(start_intent(&mut args)?)
        } else {
            None
        };
        let entries = if matches!(args.get("action").and_then(Value::as_str), Some("console" | "network")) {
            Some(entry_intent(&mut args)?)
        } else {
            None
        };
        let resize = if args.get("action").and_then(Value::as_str) == Some("viewport") {
            Some(viewport(&mut args)?)
        } else {
            None
        };
        let timed = if matches!(
            args.get("action").and_then(Value::as_str),
            Some("snapshot" | "reload" | "navigate" | "interact")
        ) {
            Some(ui_timeout(&mut args)?)
        } else {
            None
        };
        let full_page = if args.get("action").and_then(Value::as_str) == Some("screenshot") {
            Some(
                args.remove("fullPage")
                    .and_then(|value| value.as_bool())
                    .ok_or(INVALID)?,
            )
        } else {
            None
        };
        let interaction = if args.get("action").and_then(Value::as_str) == Some("interact") {
            Some(serde_json::from_value::<InteractionFacts>(
                args.remove("interactionFacts").ok_or(INVALID)?,
            ).map_err(|_| INVALID)?)
        } else {
            None
        };
        let route = if args.get("action").and_then(Value::as_str) == Some("navigate") {
            Some(
                serde_json::from_value::<RouteFacts>(args.remove("routeFacts").ok_or(INVALID)?)
                    .map_err(|_| INVALID)?,
            )
        } else {
            None
        };
        let scope: Scope = serde_json::from_value(Value::Object(args)).map_err(|_| INVALID)?;
        if !matches!(
            scope.action.as_str(),
            "stop" | "viewport" | "snapshot" | "reload" | "screenshot" | "navigate" | "start" | "interact" | "console" | "network"
        ) || scope.work.as_deref().is_some_and(|id| trim(id).is_empty())
            || scope.work.is_some() != scope.clear_revision.is_some()
        {
            return Err("INVALID_TOOL_ARGUMENTS");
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
                self.with_verified_state(|_, _, config| {
                    // The original authenticated Work turn remains the only writer.
                    if !config["workspaces"]
                        .get(&scope.workspace)
                        .is_some_and(Value::is_object)
                    {
                        return Err(match scope.action.as_str() {
                            "snapshot" => SNAPSHOT_DENIED,
                            "screenshot" => SCREENSHOT_DENIED,
                            "reload" => RELOAD_DENIED,
                            "navigate" => NAVIGATE_DENIED,
                            "interact" => INTERACT_DENIED,
                            "console" => CONSOLE_DENIED,
                            "network" => NETWORK_DENIED,
                            "start" => START_DENIED,
                            "viewport" => RESIZE_DENIED,
                            _ => DENIED,
                        });
                    }
                    if let Some(route) = route {
                        route.admit()?;
                    }
                    if let Some(facts) = interaction {
                        let order = facts.admit(timed.ok_or(INVALID)?)?;
                        channel.started()?;
                        return channel.ui_interact(&scope.workspace, order);
                    }
                    channel.started()?;
                    if let Some((limit, clear)) = entries {
                        return if scope.action == "network" {
                            channel.ui_network(&scope.workspace, limit, clear)
                        } else {
                            channel.ui_console(&scope.workspace, limit, clear)
                        };
                    }
                    if let Some(StartIntent { size, timeout, headless }) = start {
                        return channel.ui_start(&scope.workspace, size, timeout, headless);
                    }
                    if let Some(full_page) = full_page {
                        return channel.ui_screenshot(&scope.workspace, full_page);
                    }
                    match (scope.action.as_str(), resize, timed) {
                        ("viewport", Some(size), None) => {
                            channel.ui_viewport(&scope.workspace, size)
                        }
                        ("snapshot", None, Some(timeout)) => {
                            channel.ui_snapshot(&scope.workspace, timeout)
                        }
                        ("reload", None, Some(timeout)) => {
                            channel.ui_reload(&scope.workspace, timeout)
                        }
                        ("navigate", None, Some(timeout)) => {
                            channel.ui_navigate(&scope.workspace, timeout)
                        }
                        ("stop", None, None) => channel.ui_stop(&scope.workspace),
                        _ => Err(INVALID),
                    }
                })
            }),
        }))
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Host {
    version: u8,
    request_id: String,
    ui_stop: Facts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BrowserStopHost {
    version: u8,
    request_id: String,
    browser_stop: Facts,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Facts {
    ordinal: u8,
    kind: State,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum State {
    Open,
    Closing,
    Closed,
    Failed,
}

#[derive(Clone, Copy)]
enum Teardown {
    Ui,
    Browser,
}

impl Teardown {
    fn denied(self) -> &'static str {
        match self {
            Self::Ui => DENIED,
            Self::Browser => "NATIVE_BROWSER_STOP_UNAVAILABLE",
        }
    }
}

fn exchange(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    ordinal: u8,
    kind: &str,
    action: Teardown,
) -> Result<State, &'static str> {
    let request_key = match action {
        Teardown::Ui => "uiStopRequest",
        Teardown::Browser => "browserStopRequest",
    };
    let frame =
        json!({"version":VERSION,"requestId":id,(request_key):{"ordinal":ordinal,"kind":kind}});
    let denied = action.denied();
    let (version, request_id, facts) = match action {
        Teardown::Ui => {
            let reply: Host = round_trip(input, output, &frame, denied)?;
            (reply.version, reply.request_id, reply.ui_stop)
        }
        Teardown::Browser => {
            let reply: BrowserStopHost = round_trip(input, output, &frame, denied)?;
            (reply.version, reply.request_id, reply.browser_stop)
        }
    };
    if version != VERSION || request_id != id || facts.ordinal != ordinal {
        return Err(denied);
    }
    Ok(facts.kind)
}

pub(super) fn round_trip<T: serde::de::DeserializeOwned>(
    input: &mut impl BufRead,
    output: &mut impl Write,
    frame: &Value,
    denied: &'static str,
) -> Result<T, &'static str> {
    if !write_stdio_reply(output, frame, true).map_err(|_| denied)? {
        return Err(denied);
    }
    let mut bytes = Vec::new();
    let n = input
        .by_ref()
        .take(MAX_FRAME + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|_| denied)?;
    if n as u64 > MAX_FRAME || !bytes.ends_with(b"\n") {
        return Err(denied);
    }
    serde_json::from_slice(&bytes).map_err(|_| denied)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ViewportHost {
    version: u8,
    request_id: String,
    ui_viewport: ViewportAck,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ViewportAck {
    ordinal: u8,
    width: u16,
    height: u16,
}

pub(super) fn resize(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    [width, height]: [u16; 2],
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"uiViewportRequest":{"ordinal":0,"width":width,"height":height}});
    let reply: ViewportHost = round_trip(input, output, &frame, RESIZE_DENIED)?;
    let ack = reply.ui_viewport;
    if reply.version != VERSION
        || reply.request_id != id
        || ack.ordinal != 0
        || ack.width != width
        || ack.height != height
    {
        return Err(RESIZE_DENIED);
    }
    Ok(
        json!({"ok":true,"workspace":alias,"action":"viewport","viewport":{"width":width,"height":height}}),
    )
}

fn entry_intent(args: &mut Map<String, Value>) -> Result<(u16, bool), &'static str> {
    let limit = match args.remove("maxEntries").ok_or(INVALID)? {
        Value::Null => 100,
        value => value.as_f64()
            .filter(|number| number.is_finite())
            .map(|number| number.floor().clamp(1.0, 200.0) as u16)
            .ok_or(INVALID)?,
    };
    let clear = args.remove("clear").and_then(|value| value.as_bool()).ok_or(INVALID)?;
    Ok((limit, clear))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ConsoleHost {
    version: u8,
    request_id: String,
    ui_console: EntryAck,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NetworkHost {
    version: u8,
    request_id: String,
    ui_network: EntryAck,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EntryAck {
    ordinal: u8,
    count: u16,
    cleared: bool,
}

impl EntryAck {
    fn valid(&self, limit: u16, clear: bool) -> bool {
        self.ordinal == 0 && self.count <= limit && self.cleared == clear
    }
}

pub(super) fn console(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    limit: u16,
    clear: bool,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "uiConsoleRequest":{"ordinal":0,"limit":limit,"clear":clear}});
    let reply: ConsoleHost = round_trip(input, output, &frame, CONSOLE_DENIED)?;
    let ack = reply.ui_console;
    if reply.version != VERSION || reply.request_id != id || !ack.valid(limit, clear) {
        return Err(CONSOLE_DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"console","count":ack.count,"cleared":clear}))
}

pub(super) fn network(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    limit: u16,
    clear: bool,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "uiNetworkRequest":{"ordinal":0,"limit":limit,"clear":clear}});
    let reply: NetworkHost = round_trip(input, output, &frame, NETWORK_DENIED)?;
    let ack = reply.ui_network;
    if reply.version != VERSION || reply.request_id != id || !ack.valid(limit, clear) {
        return Err(NETWORK_DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"network","count":ack.count,"cleared":clear}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SnapshotHost {
    version: u8,
    request_id: String,
    ui_snapshot: SnapshotAck,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SnapshotAck {
    ordinal: u8,
    units: u32,
}

pub(super) fn snapshot(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    timeout: u64,
) -> ActionResult {
    let max_units = MAX_SNAPSHOT_UNITS + 1;
    let frame = json!({"version":VERSION,"requestId":id,
        "uiSnapshotRequest":{"ordinal":0,"timeoutMs":timeout,"maxUnits":max_units}});
    let reply: SnapshotHost = round_trip(input, output, &frame, SNAPSHOT_DENIED)?;
    let ack = reply.ui_snapshot;
    if reply.version != VERSION
        || reply.request_id != id
        || ack.ordinal != 0
        || ack.units > max_units
    {
        return Err(SNAPSHOT_DENIED);
    }
    // The opaque host retains at most one code unit beyond the public limit.
    // Only disclose the exact slice length and suffix, never page data.
    let truncated = ack.units > MAX_SNAPSHOT_UNITS;
    Ok(
        json!({"ok":true,"workspace":alias,"action":"snapshot","units":ack.units.min(MAX_SNAPSHOT_UNITS),
        "truncated":truncated,"suffix":if truncated { "\n[truncated]" } else { "" }}),
    )
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReloadHost {
    version: u8,
    request_id: String,
    ui_reload: NavigationAck,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NavigationAck {
    ordinal: u8,
    // Value is required (unlike Option); Playwright can reply with null.
    status_code: Value,
}

pub(super) fn reload(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    timeout: u64,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "uiReloadRequest":{"ordinal":0,"timeoutMs":timeout}});
    let reply: ReloadHost = round_trip(input, output, &frame, RELOAD_DENIED)?;
    let ack = reply.ui_reload;
    if reply.version != VERSION
        || reply.request_id != id
        || ack.ordinal != 0
        || !(ack.status_code.is_null()
            || ack
                .status_code
                .as_u64()
                .is_some_and(|code| u16::try_from(code).is_ok()))
    {
        return Err(RELOAD_DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"reload","statusCode":ack.status_code}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ScreenshotHost {
    version: u8,
    request_id: String,
    ui_screenshot: ScreenshotAck,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct ScreenshotAck {
    ordinal: u8,
    full_page: bool,
    bytes: u32,
    width: u32,
    height: u32,
    viewport_width: u32,
    viewport_height: u32,
}

pub(super) fn screenshot(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    full_page: bool,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "uiScreenshotRequest":{"ordinal":0,"fullPage":full_page}});
    let reply: ScreenshotHost = round_trip(input, output, &frame, SCREENSHOT_DENIED)?;
    if reply.version != VERSION || reply.request_id != id {
        return Err(SCREENSHOT_DENIED);
    }
    screenshot_projection(alias, full_page, reply.ui_screenshot, SCREENSHOT_DENIED)
}

// The same bounded PNG projection serves UI and Browser, but neither
// accepts the other tool's host frame.
pub(super) fn screenshot_projection(
    alias: &str,
    full_page: bool,
    ack: ScreenshotAck,
    denied: &'static str,
) -> ActionResult {
    if ack.ordinal != 0
        || ack.full_page != full_page
        || !(1..=MAX_SCREENSHOT_BYTES).contains(&ack.bytes)
        || [
            ack.width,
            ack.height,
            ack.viewport_width,
            ack.viewport_height,
        ]
        .contains(&0)
    {
        return Err(denied);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"screenshot",
        "viewport":{"width":ack.viewport_width,"height":ack.viewport_height},
        "image":{"mimeType":"image/png","bytes":ack.bytes,"width":ack.width,"height":ack.height,"fullPage":full_page}}))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartHost {
    version: u8,
    request_id: String,
    ui_start: StartAck,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StartAck {
    ordinal: u8,
    width: u16,
    height: u16,
    headless: bool,
    status_code: Value,
}

pub(super) fn start(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    [width, height]: [u16; 2],
    timeout: u64,
    headless: bool,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"uiStartRequest":{
        "ordinal":0,"width":width,"height":height,"timeoutMs":timeout,"headless":headless}});
    let reply: StartHost = round_trip(input, output, &frame, START_DENIED)?;
    let ack = reply.ui_start;
    if reply.version != VERSION
        || reply.request_id != id
        || ack.ordinal != 0
        || ack.width != width
        || ack.height != height
        || ack.headless != headless
        || !(ack.status_code.is_null()
            || ack.status_code.as_u64().is_some_and(|code| u16::try_from(code).is_ok()))
    {
        return Err(START_DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"start","viewport":{"width":width,"height":height},
        "statusCode":ack.status_code}))
}

// The host performs the original WHATWG parse against the held origin.
// These fixed lexical facts are inputs, not a delegated authorization.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RouteFacts {
    leading_slash: bool,
    protocol_relative: bool,
    backslash: bool,
    resolution: RouteResolution,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
enum RouteResolution {
    NotParsed,
    Invalid,
    OtherOrigin,
    SameOrigin,
}

impl RouteFacts {
    fn admit(self) -> Result<(), &'static str> {
        let lexical = self.leading_slash && !self.protocol_relative && !self.backslash;
        if (self.protocol_relative && !self.leading_slash)
            || lexical == (self.resolution == RouteResolution::NotParsed)
        {
            return Err(INVALID);
        }
        // Keep the order of the stock normalizeUiRoute errors.
        if !self.leading_slash {
            return Err("UI_NAVIGATE_ROUTE_LOCAL_PATH");
        }
        if self.protocol_relative {
            return Err("UI_NAVIGATE_ROUTE_PROTOCOL_RELATIVE");
        }
        if self.backslash {
            return Err("UI_NAVIGATE_ROUTE_BACKSLASH");
        }
        match self.resolution {
            RouteResolution::Invalid => Err("UI_NAVIGATE_ROUTE_INVALID_URL"),
            RouteResolution::OtherOrigin => Err("UI_NAVIGATE_ROUTE_ORIGIN"),
            RouteResolution::SameOrigin => Ok(()),
            RouteResolution::NotParsed => Err(INVALID),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NavigateHost {
    version: u8,
    request_id: String,
    ui_navigate: NavigationAck,
}

pub(super) fn navigate(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    timeout: u64,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,
        "uiNavigateRequest":{"ordinal":0,"timeoutMs":timeout}});
    let reply: NavigateHost = round_trip(input, output, &frame, NAVIGATE_DENIED)?;
    let ack = reply.ui_navigate;
    if reply.version != VERSION
        || reply.request_id != id
        || ack.ordinal != 0
        || !(ack.status_code.is_null()
            || ack
                .status_code
                .as_u64()
                .is_some_and(|code| u16::try_from(code).is_ok()))
    {
        return Err(NAVIGATE_DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"navigate","statusCode":ack.status_code}))
}

// The target itself, user input and browser metadata stay on the page host.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub(super) enum Interaction {
    Click,
    Fill,
    Press,
    Select,
    Hover,
    Wait,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum TargetKind {
    Role,
    Text,
    Label,
    Placeholder,
    Testid,
    Css,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "lowercase")]
enum WaitFor {
    Visible,
    Hidden,
    Attached,
    Detached,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InteractionFacts {
    interaction: Interaction,
    by: TargetKind,
    key_present: bool,
    selection_present: bool,
    #[serde(deserialize_with = "Option::deserialize")]
    state: Option<WaitFor>,
}

#[derive(Debug, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InteractionOrder {
    ordinal: u8,
    interaction: Interaction,
    by: TargetKind,
    #[serde(deserialize_with = "Option::deserialize")]
    state: Option<WaitFor>,
    timeout_ms: u64,
}

impl InteractionFacts {
    fn admit(self, timeout_ms: u64) -> Result<InteractionOrder, &'static str> {
        if (self.key_present && self.interaction != Interaction::Press)
            || (self.selection_present && self.interaction != Interaction::Select)
            || (self.state.is_some() && self.interaction != Interaction::Wait)
        {
            return Err(INVALID);
        }
        let state = match self.interaction {
            Interaction::Press if !self.key_present => return Err("UI_INTERACT_KEY_REQUIRED"),
            Interaction::Select if !self.selection_present => return Err("UI_INTERACT_SELECT_REQUIRED"),
            Interaction::Wait => Some(self.state.unwrap_or(WaitFor::Visible)),
            _ => None,
        };
        Ok(InteractionOrder {
            ordinal: 0,
            interaction: self.interaction,
            by: self.by,
            state,
            timeout_ms,
        })
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct InteractionHost {
    version: u8,
    request_id: String,
    ui_interact: InteractionOrder,
}

pub(super) fn interact(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    order: InteractionOrder,
) -> ActionResult {
    let frame = json!({"version":VERSION,"requestId":id,"uiInteractRequest":order});
    let reply: InteractionHost = round_trip(input, output, &frame, INTERACT_DENIED)?;
    if reply.version != VERSION || reply.request_id != id || reply.ui_interact != order {
        return Err(INTERACT_DENIED);
    }
    Ok(json!({"ok":true,"workspace":alias,"action":"interact","interaction":order.interaction}))
}

pub(super) fn run(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
) -> ActionResult {
    run_teardown(input, output, id, alias, Teardown::Ui)
}

pub(super) fn run_browser(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
) -> ActionResult {
    run_teardown(input, output, id, alias, Teardown::Browser)
}

fn run_teardown(
    input: &mut impl BufRead,
    output: &mut impl Write,
    id: &str,
    alias: &str,
    action: Teardown,
) -> ActionResult {
    let operation = match exchange(input, output, id, 0, "observe", action)? {
        State::Open => "close",
        State::Closing => "join",
        _ => return Err(action.denied()),
    };
    match exchange(input, output, id, 1, operation, action)? {
        State::Closed => {
            Ok(json!({"ok":true,"workspace":alias,"action":"stop","status":"stopped"}))
        }
        State::Failed => {
            Ok(json!({"ok":false,"workspace":alias,"action":"stop","closeFailed":true}))
        }
        _ => Err(action.denied()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_stop_requires_one_scoped_browser_close_or_join() {
        for (observed, order, settled, ok) in [
            ("open", "close", "closed", true),
            ("closing", "join", "closed", true),
            ("closing", "join", "failed", false),
        ] {
            let observation = json!({"version":VERSION,"requestId":"id","browserStop":{"ordinal":0,"kind":observed}});
            let receipt = json!({"version":VERSION,"requestId":"id","browserStop":{"ordinal":1,"kind":settled}});
            let mut output = Vec::new();
            let frames = format!("{observation}\n{receipt}\n");
            let body = run_browser(&mut frames.as_bytes(), &mut output, "id", "app").unwrap();
            assert_eq!(body["ok"], ok);
            assert_eq!(body["action"], "stop");
            assert_eq!(body["workspace"], "app");
            assert_eq!(body.get("sessionId"), None);
            let emitted: Vec<Value> = std::str::from_utf8(&output).unwrap().lines()
                .map(|line| serde_json::from_str(line).unwrap())
                .collect();
            assert_eq!(emitted, vec![
                json!({"version":VERSION,"requestId":"id","browserStopRequest":{"ordinal":0,"kind":"observe"}}),
                json!({"version":VERSION,"requestId":"id","browserStopRequest":{"ordinal":1,"kind":order}}),
            ]);
            for malformed in [
                format!("{observation}\n"),
                frames.replace(r#""requestId":"id""#, r#""requestId":"other""#),
                frames.replace("\"browserStop\"", "\"uiStop\""),
            ] {
                assert_eq!(run_browser(&mut malformed.as_bytes(), &mut Vec::new(), "id", "app"),
                    Err("NATIVE_BROWSER_STOP_UNAVAILABLE"));
            }
        }
    }

    #[test]
    fn ui_reload_observes_one_strict_browser_status_without_page_data() {
        for status in [json!(200), json!(404), json!(599), Value::Null] {
            let ack = format!(
                "{}\n",
                json!({"version":VERSION,"requestId":"id","uiReload":{"ordinal":0,"statusCode":status}})
            );
            let mut out = Vec::new();
            assert_eq!(
                reload(&mut ack.as_bytes(), &mut out, "id", "w", 421),
                Ok(json!({"ok":true,"workspace":"w","action":"reload","statusCode":status}))
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&out).unwrap(),
                json!({"version":VERSION,"requestId":"id","uiReloadRequest":{"ordinal":0,"timeoutMs":421}})
            );
            for bad in [
                ack.replace(r#""id""#, r#""foreign""#),
                ack.replace(r#""ordinal":0"#, r#""ordinal":0,"url":"private""#),
                ack.replace(r#""ordinal":0"#, r#""ordinal":1"#),
                ack.replace(&format!(r#","statusCode":{status}"#), ""),
                ack.replace(
                    &format!(r#""statusCode":{status}"#),
                    r#""statusCode":false"#,
                ),
                ack.replace(
                    &format!(r#""statusCode":{status}"#),
                    r#""statusCode":65536"#,
                ),
                ack.trim_end().to_string(),
            ] {
                assert_eq!(
                    reload(&mut bad.as_bytes(), &mut Vec::new(), "id", "w", 421),
                    Err(RELOAD_DENIED)
                );
            }
        }
    }

    #[test]
    fn start_intent_is_bounded_and_retains_optional_defaults() {
        let mut input = json!({"width":null,"height":733.25,"timeoutMs":null,"headless":false,"allowedPortCount":2})
            .as_object().unwrap().clone();
        let intent = start_intent(&mut input).unwrap();
        assert_eq!(intent.size, [1440, 733]);
        assert_eq!(intent.timeout, 10_000);
        assert!(!intent.headless);
        assert!(input.is_empty());
        for count in [0, 11] {
            let mut invalid = json!({"width":null,"height":null,"timeoutMs":0,"headless":true,"allowedPortCount":count})
                .as_object().unwrap().clone();
            assert_eq!(start_intent(&mut invalid).err(), Some(INVALID));
        }
        let mut input = json!({"width":9000,"height":null,"timeoutMs":0,"headless":true,"allowedPortCount":1})
            .as_object().unwrap().clone();
        let intent = start_intent(&mut input).unwrap();
        assert_eq!(intent.size, [3840, 900]);
        assert_eq!(intent.timeout, 100);
    }

    #[test]
    fn start_owns_the_reply_only_after_one_same_request_launch_ack() {
        let parsed = |ack: Value| {
            let mut input = std::io::Cursor::new(format!("{ack}\n").into_bytes());
            let mut output = Vec::new();
            let reply = start(&mut input, &mut output, "fixture", "app", [1440, 900], 10_000, true);
            let emitted: Value = serde_json::from_slice(&output).unwrap();
            (reply, emitted)
        };
        let ack = json!({"version":VERSION,"requestId":"fixture","uiStart":{
            "ordinal":0,"width":1440,"height":900,"headless":true,"statusCode":200}});
        let (reply, emitted) = parsed(ack.clone());
        assert_eq!(emitted, json!({"version":VERSION,"requestId":"fixture","uiStartRequest":{
            "ordinal":0,"width":1440,"height":900,"headless":true,"timeoutMs":10000}}));
        assert_eq!(reply.unwrap(), json!({"ok":true,"workspace":"app","action":"start",
            "viewport":{"width":1440,"height":900},"statusCode":200}));
        for (field, value) in [("ordinal",json!(1)),("width",json!(1439)),("headless",json!(false)),("statusCode",json!("200")),("url",json!("discard"))] {
            let mut other = ack.clone();
            other["uiStart"][field] = value;
            assert_eq!(parsed(other).0, Err(START_DENIED));
        }
        let mut other = ack.clone();
        other["requestId"] = json!("wrong");
        assert_eq!(parsed(other).0, Err(START_DENIED));
    }

    #[test]
    fn interact_is_one_closed_order_bound_to_the_request_and_receipt() {
        let facts = |verb: &str, by: &str| json!({"interaction":verb, "by":by,
            "keyPresent":verb=="press", "selectionPresent":verb=="select", "state":null});
        let admit = |input| serde_json::from_value::<InteractionFacts>(input)
            .map_err(|_| INVALID).and_then(|f| f.admit(512));
        for verb in ["click","fill","press","select","hover","wait"] {
            for by in ["role","text","label","placeholder","testid","css"] {
                let input = facts(verb, by);
                let order = admit(input.clone()).unwrap();
                let ack = json!({"version":VERSION,"requestId":"x","uiInteract":order});
                let mut out = Vec::new();
                assert_eq!(interact(&mut format!("{ack}\n").as_bytes(), &mut out, "x", "app", order),
                    Ok(json!({"ok":true,"workspace":"app","action":"interact","interaction":verb})));
                let expected_state = (verb == "wait").then_some("visible");
                assert_eq!(serde_json::from_slice::<Value>(&out).unwrap(),
                    json!({"version":VERSION,"requestId":"x","uiInteractRequest":{
                        "ordinal":0,"interaction":verb,"by":by,"state":expected_state,"timeoutMs":512}}));
                for field in ["ordinal","interaction","by","timeoutMs","state","unexpected"] {
                    let mut bad = ack.clone();
                    bad["uiInteract"][field] = json!("bad");
                    let mut out = Vec::new();
                    assert_eq!(interact(&mut format!("{bad}\n").as_bytes(), &mut out, "x", "app",
                        admit(input.clone()).unwrap()), Err(INTERACT_DENIED));
                    assert_eq!(out.iter().filter(|&&c| c == b'\n').count(), 1);
                }
                let mut missing = ack.clone();
                missing["uiInteract"].as_object_mut().unwrap().remove("state");
                assert_eq!(interact(&mut format!("{missing}\n").as_bytes(), &mut Vec::new(), "x", "app",
                    admit(input.clone()).unwrap()), Err(INTERACT_DENIED));
                for lost in [String::new(), format!("{ack}\n")] {
                    let mut out = Vec::new();
                    assert_eq!(interact(&mut lost.as_bytes(), &mut out, "another", "app",
                        admit(input.clone()).unwrap()), Err(INTERACT_DENIED));
                    assert_eq!(out.iter().filter(|&&c| c == b'\n').count(), 1);
                }
            }
        }
        for state in ["visible","hidden","attached","detached"] {
            let mut input = facts("wait","role");
            input["state"] = json!(state);
            assert_eq!(json!(admit(input).unwrap().state), json!(state));
        }
        assert_eq!(admit(facts("other","role")), Err(INVALID));
        assert_eq!(admit(facts("click","frame")), Err(INVALID));
        let mut extra = facts("hover","role");
        extra["input"] = json!("never");
        assert_eq!(admit(extra), Err(INVALID));
        for (verb, error) in [("press","UI_INTERACT_KEY_REQUIRED"),("select","UI_INTERACT_SELECT_REQUIRED")] {
            let mut input = facts("fill","text");
            input["interaction"] = json!(verb);
            assert_eq!(admit(input), Err(error));
        }
    }

    #[test]
    fn network_rejects_wrong_ack_channel_ordinal_count_and_clear() {
        let ack = json!({"version":VERSION,"requestId":"network-a",
            "uiNetwork":{"ordinal":0,"count":2,"cleared":true}});
        let mut output = Vec::new();
        assert_eq!(network(&mut format!("{ack}\n").as_bytes(), &mut output, "network-a", "app", 2, true),
            Ok(json!({"ok":true,"workspace":"app","action":"network","count":2,"cleared":true})));
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"network-a",
                "uiNetworkRequest":{"ordinal":0,"limit":2,"clear":true}}));
        let wrong_channel = json!({"version":VERSION,"requestId":"network-a","uiConsole":ack["uiNetwork"]});
        assert_eq!(network(&mut format!("{wrong_channel}\n").as_bytes(), &mut Vec::new(), "network-a", "app", 2, true),
            Err(NETWORK_DENIED));
        for (field, value) in [
            ("ordinal", json!(1)), ("count", json!(3)), ("cleared", json!(false)), ("networkEntries", json!([]))
        ] {
            let mut bad = ack.clone();
            bad["uiNetwork"][field] = value;
            assert_eq!(network(&mut format!("{bad}\n").as_bytes(), &mut Vec::new(), "network-a", "app", 2, true),
                Err(NETWORK_DENIED));
        }
        assert_eq!(network(&mut format!("{ack}\n").as_bytes(), &mut Vec::new(), "wrong-turn", "app", 2, true),
            Err(NETWORK_DENIED));
    }

    #[test]
    fn console_chooses_a_bounded_single_take_and_validates_its_ack() {
        for (max, expected) in [(Value::Null, 100), (json!(2.75), 2), (json!(0), 1), (json!(900), 200)] {
            let mut args = json!({"maxEntries":max,"clear":true}).as_object().unwrap().clone();
            assert_eq!(entry_intent(&mut args), Ok((expected, true)));
            assert!(args.is_empty());
        }
        let ack = json!({"version":VERSION,"requestId":"console-a",
            "uiConsole":{"ordinal":0,"count":2,"cleared":true}});
        let mut output = Vec::new();
        assert_eq!(console(&mut format!("{ack}\n").as_bytes(), &mut output, "console-a", "app", 2, true),
            Ok(json!({"ok":true,"workspace":"app","action":"console","count":2,"cleared":true})));
        assert_eq!(serde_json::from_slice::<Value>(&output).unwrap(),
            json!({"version":VERSION,"requestId":"console-a",
                "uiConsoleRequest":{"ordinal":0,"limit":2,"clear":true}}));
        for (field, value) in [
            ("ordinal", json!(1)), ("count", json!(3)), ("cleared", json!(false)), ("consoleEntries", json!([]))
        ] {
            let mut bad = ack.clone();
            bad["uiConsole"][field] = value;
            assert_eq!(console(&mut format!("{bad}\n").as_bytes(), &mut Vec::new(), "console-a", "app", 2, true),
                Err(CONSOLE_DENIED));
        }
        assert_eq!(console(&mut format!("{ack}\n").as_bytes(), &mut Vec::new(), "wrong-turn", "app", 2, true),
            Err(CONSOLE_DENIED));
    }

    #[test]
    fn ui_navigate_admission_uses_exact_facts_and_timeout() {
        for (leading, relative, backslash, resolution, expected) in [
            (
                false,
                false,
                true,
                "notParsed",
                Err("UI_NAVIGATE_ROUTE_LOCAL_PATH"),
            ),
            (
                true,
                true,
                true,
                "notParsed",
                Err("UI_NAVIGATE_ROUTE_PROTOCOL_RELATIVE"),
            ),
            (
                true,
                false,
                true,
                "notParsed",
                Err("UI_NAVIGATE_ROUTE_BACKSLASH"),
            ),
            (
                true,
                false,
                false,
                "invalid",
                Err("UI_NAVIGATE_ROUTE_INVALID_URL"),
            ),
            (
                true,
                false,
                false,
                "otherOrigin",
                Err("UI_NAVIGATE_ROUTE_ORIGIN"),
            ),
            (true, false, false, "sameOrigin", Ok(())),
            (true, false, false, "notParsed", Err(INVALID)),
            (false, false, false, "sameOrigin", Err(INVALID)),
        ] {
            let facts: RouteFacts = serde_json::from_value(json!({
                "leadingSlash":leading,"protocolRelative":relative,"backslash":backslash,"resolution":resolution
            })).unwrap();
            assert_eq!(facts.admit(), expected);
        }
        assert!(serde_json::from_value::<RouteFacts>(json!({
            "leadingSlash":true,"protocolRelative":false,"backslash":false,"resolution":"sameOrigin","url":"/private"
        })).is_err());
        for (value, expected) in [
            (Value::Null, 10_000),
            (json!(0), 100),
            (json!(421.75), 421),
            (json!(30001), 30_000),
        ] {
            let mut args = json!({"timeoutMs":value});
            assert_eq!(ui_timeout(args.as_object_mut().unwrap()), Ok(expected));
        }
    }

    #[test]
    fn ui_navigate_has_a_nullable_scalar_receipt_and_no_second_effect() {
        for status in [json!(200), json!(302), Value::Null] {
            let ack = json!({"version":VERSION,"requestId":"id","uiNavigate":{"ordinal":0,"statusCode":status}});
            let mut out = Vec::new();
            assert_eq!(
                navigate(&mut format!("{ack}\n").as_bytes(), &mut out, "id", "w", 421),
                Ok(json!({"ok":true,"workspace":"w","action":"navigate","statusCode":status}))
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&out).unwrap(),
                json!({"version":VERSION,"requestId":"id","uiNavigateRequest":{"ordinal":0,"timeoutMs":421}})
            );
            for (key, value) in [
                ("ordinal", json!(1)),
                ("statusCode", json!(-1)),
                ("statusCode", json!(65536)),
                ("url", json!("private")),
            ] {
                let mut wrong = ack.clone();
                wrong["uiNavigate"][key] = value;
                assert_eq!(
                    navigate(
                        &mut format!("{wrong}\n").as_bytes(),
                        &mut Vec::new(),
                        "id",
                        "w",
                        421
                    ),
                    Err(NAVIGATE_DENIED)
                );
            }
        }
    }

    #[test]
    fn ui_screenshot_owns_only_bounded_png_metadata() {
        for (full_page, height) in [(false, 733), (true, 860)] {
            let ack = json!({"version":VERSION,"requestId":"id","uiScreenshot":{
                "ordinal":0,"fullPage":full_page,"bytes":MAX_SCREENSHOT_BYTES,
                "width":901,"height":height,"viewportWidth":901,"viewportHeight":733}});
            let reply = format!("{ack}\n");
            let mut out = Vec::new();
            assert_eq!(
                screenshot(&mut reply.as_bytes(), &mut out, "id", "w", full_page),
                Ok(json!({"ok":true,"workspace":"w","action":"screenshot",
                    "viewport":{"width":901,"height":733},
                    "image":{"mimeType":"image/png","bytes":MAX_SCREENSHOT_BYTES,"width":901,"height":height,"fullPage":full_page}}))
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&out).unwrap(),
                json!({"version":VERSION,"requestId":"id","uiScreenshotRequest":{"ordinal":0,"fullPage":full_page}})
            );
            for (key, value) in [
                ("ordinal", json!(1)),
                ("fullPage", json!(!full_page)),
                ("bytes", json!(0)),
                ("bytes", json!(MAX_SCREENSHOT_BYTES + 1)),
                ("viewportHeight", json!(0)),
                ("width", json!(0)),
                ("data", json!("pixels")),
            ] {
                let mut wrong = ack.clone();
                wrong["uiScreenshot"][key] = value;
                assert_eq!(
                    screenshot(
                        &mut format!("{wrong}\n").as_bytes(),
                        &mut Vec::new(),
                        "id",
                        "w",
                        full_page
                    ),
                    Err(SCREENSHOT_DENIED)
                );
            }
            assert_eq!(
                screenshot(
                    &mut reply.as_bytes(),
                    &mut Vec::new(),
                    "foreign",
                    "w",
                    full_page
                ),
                Err(SCREENSHOT_DENIED)
            );
        }
    }

    #[test]
    fn ui_snapshot_uses_bounded_utf16_units_and_exact_observation() {
        for (value, expected) in [
            (Value::Null, 10_000),
            (json!(-1.5), 100),
            (json!(421.98), 421),
            (json!(900_000), 30_000),
        ] {
            let mut args = json!({"timeoutMs":value});
            assert_eq!(ui_timeout(args.as_object_mut().unwrap()), Ok(expected));
        }
        let mut args = json!({"timeoutMs":"invalid"});
        assert_eq!(ui_timeout(args.as_object_mut().unwrap()), Err(INVALID));
        for units in [0, 65_535, 65_536, 65_537] {
            let ack = format!(
                "{}\n",
                json!({"version":VERSION,"requestId":"id","uiSnapshot":{"ordinal":0,"units":units}})
            );
            let mut out = Vec::new();
            let expected = units > 65_536;
            assert_eq!(
                snapshot(&mut ack.as_bytes(), &mut out, "id", "w", 421),
                Ok(
                    json!({"ok":true,"workspace":"w","action":"snapshot","units":units.min(65_536),
                    "truncated":expected,"suffix":if expected { "\n[truncated]" } else { "" }})
                )
            );
            assert_eq!(
                serde_json::from_slice::<Value>(&out).unwrap(),
                json!({"version":VERSION,
                "requestId":"id","uiSnapshotRequest":{"ordinal":0,"timeoutMs":421,"maxUnits":65_537}})
            );
            for bad in [
                ack.replace(r#""id""#, r#""foreign""#),
                ack.replace(r#""ordinal":0"#, r#""ordinal":0,"title":"private""#),
                ack.replace(r#""ordinal":0"#, r#""ordinal":1"#),
                ack.replace(&format!(r#""units":{units}"#), r#""units":65538"#),
                ack.trim_end().to_string(),
            ] {
                assert_eq!(
                    snapshot(&mut bad.as_bytes(), &mut Vec::new(), "id", "w", 421),
                    Err(SNAPSHOT_DENIED)
                );
            }
        }
    }

    #[test]
    fn exact_bounded_viewport_receipt_does_not_carry_session_or_url() {
        for (w, h, expected) in [
            (320., 240., [320, 240]),
            (901.875, 733.25, [901, 733]),
            (3840., 2160., [3840, 2160]),
        ] {
            let mut args = json!({"width":w,"height":h});
            assert_eq!(viewport(args.as_object_mut().unwrap()), Ok(expected));
            assert_eq!(args, json!({}));
        }
        for mut bad in [
            json!({"width":900}),
            json!({"width":"900","height":700}),
            json!({"width":319.9,"height":700}),
            json!({"width":3841,"height":700}),
            json!({"width":800,"height":239}),
            json!({"width":800,"height":2161}),
        ] {
            assert_eq!(viewport(bad.as_object_mut().unwrap()), Err(INVALID));
        }
        let ack = format!(
            "{}\n",
            json!({"version":VERSION,"requestId":"id","uiViewport":{"ordinal":0,"width":901,"height":733}})
        );
        let mut out = Vec::new();
        assert_eq!(
            resize(&mut ack.as_bytes(), &mut out, "id", "w", [901, 733]),
            Ok(
                json!({"ok":true,"workspace":"w","action":"viewport","viewport":{"width":901,"height":733}})
            )
        );
        assert_eq!(
            serde_json::from_slice::<Value>(&out).unwrap(),
            json!({"version":VERSION,"requestId":"id","uiViewportRequest":{"ordinal":0,"width":901,"height":733}})
        );
        for bad in [
            ack.replace("\"id\"", "\"foreign\""),
            ack.replace("901", "902"),
            ack.replace("733", "734"),
            ack.replace("\"ordinal\":0", "\"ordinal\":1"),
            ack.replace("\"ordinal\":0", "\"ordinal\":0,\"ordinal\":0"),
            ack.replace("\"width\":901", "\"url\":\"private\",\"width\":901"),
            ack.trim_end().to_owned(),
            reply("id", 0, "closed"),
            " ".repeat(MAX_FRAME as usize) + &ack,
        ] {
            assert_eq!(
                resize(&mut bad.as_bytes(), &mut Vec::new(), "id", "w", [901, 733]),
                Err(RESIZE_DENIED)
            );
        }
    }

    fn reply(id: &str, ordinal: u8, kind: &str) -> String {
        format!(
            "{}\n",
            json!({"version":VERSION,"requestId":id,"uiStop":{"ordinal":ordinal,"kind":kind}})
        )
    }

    #[test]
    fn one_close_or_join_after_attributed_observation() {
        for (state, command, result, expected) in [
            (
                "open",
                "close",
                "closed",
                json!({"ok":true,"workspace":"w","action":"stop","status":"stopped"}),
            ),
            (
                "closing",
                "join",
                "failed",
                json!({"ok":false,"workspace":"w","action":"stop","closeFailed":true}),
            ),
        ] {
            let frames = reply("id", 0, state) + &reply("id", 1, result);
            let mut output = Vec::new();
            assert_eq!(
                run(&mut frames.as_bytes(), &mut output, "id", "w"),
                Ok(expected)
            );
            let requests: Vec<Value> = std::str::from_utf8(&output)
                .unwrap()
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap()["uiStopRequest"].clone())
                .collect();
            assert_eq!(
                requests,
                [
                    json!({"ordinal":0,"kind":"observe"}),
                    json!({"ordinal":1,"kind":command})
                ]
            );
        }
    }

    #[test]
    fn private_slots_foreign_turns_and_incomplete_acknowledgements_fail_closed() {
        let first = reply("id", 0, "open");
        for frames in [
            reply("foreign", 0, "open"),
            reply("id", 0, "closed"),
            first.replace("\"open\"", "\"open\",\"sessionId\":\"private\""),
            first.clone() + &reply("id", 0, "closed"),
            first.clone() + &reply("id", 1, "closing"),
            first.clone()
                + &reply("id", 1, "closed").replace("\"closed\"", "\"closed\",\"ordinal\":1"),
            first.clone() + reply("id", 1, "closed").trim_end(),
            first.clone() + &" ".repeat(MAX_FRAME as usize) + &reply("id", 1, "closed"),
        ] {
            assert_eq!(
                run(&mut frames.as_bytes(), &mut Vec::new(), "id", "w"),
                Err(DENIED)
            );
        }
    }
}
