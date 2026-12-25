//! Native, bounded Observe effect for an already authorized Windows target.
//! The existing host is responsible for action/session approvals and the Work
//! lease. A target receipt is checked against live OS identity at every effect
//! boundary. This module does not publish or open a transport.
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeSet, VecDeque}, ffi::c_void, mem::size_of, path::Path, time::Instant};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT, WAIT_TIMEOUT},
        Graphics::{Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute}, Gdi::{
            GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONULL, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromRect,
        }},
        Storage::Packaging::Appx::{GetApplicationUserModelId, GetPackageFamilyName},
        System::{Com::{CLSCTX_INPROC_SERVER, CoCreateInstance}, Threading::{
            GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
            PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW, WaitForSingleObject,
        }, WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize}},
        UI::{Accessibility::{
            CUIAutomation8, IUIAutomation, IUIAutomation2, IUIAutomationElement,
            UIA_ExpandCollapsePatternId, UIA_InvokePatternId, UIA_SelectionItemPatternId,
            UIA_TogglePatternId, UIA_ValuePatternId,
        }, HiDpi::{
            DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
        }, WindowsAndMessaging::{
            EnumChildWindows, GA_ROOT, GetAncestor, GetWindowRect, GetWindowThreadProcessId, IsIconic,
            IsWindow, IsWindowVisible,
        }},
    },
    core::{BOOL, Interface, PWSTR},
};

const STALE: &str = "APP_TARGET_STALE";
const UNAVAILABLE: &str = "COMPUTER_OBSERVE_UNAVAILABLE";
const TIMEOUT: &str = "COMPUTER_OBSERVE_TIMEOUT";
const PATH_LIMIT: usize = 32_768;
const DESCENDANT_LIMIT: usize = 128;
const ELEMENT_LIMIT: usize = 300;
const DOTNET_FILETIME_OFFSET: u64 = 504_911_232_000_000_000;

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProcessIdentity {
    process_id: u32,
    process_started_at: String,
    executable_path: String,
    package_family: String,
    application_id: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct WindowIdentity {
    window_id: String,
    process: ProcessIdentity,
    content: Option<Box<WindowIdentity>>,
}

struct Process(HANDLE);
impl Drop for Process {
    fn drop(&mut self) {
        // SAFETY: the handle was acquired once and is owned by this guard.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn parse_handle(raw: &str) -> Result<HWND, &'static str> {
    let value: isize = raw.parse().map_err(|_| STALE)?;
    if value == 0 || value.to_string() != raw { return Err(STALE); }
    Ok(HWND(value as *mut c_void))
}

fn window_pid(window: HWND) -> Result<u32, &'static str> {
    let mut pid = 0;
    // SAFETY: Win32 validates the value; the PID destination is a live u32.
    let tid = unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    if tid == 0 || pid == 0 { return Err(STALE); }
    Ok(pid)
}

fn process_alive(process: &Process) -> bool {
    // SAFETY: a held process handle with SYNCHRONIZE, and zero wait.
    unsafe { WaitForSingleObject(process.0, 0) == WAIT_TIMEOUT }
}

fn creation_ticks(process: &Process) -> Result<u64, &'static str> {
    let (mut created, mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: the held process handle has query-limited access; outputs are writable.
    unsafe { GetProcessTimes(process.0, &mut created, &mut exited, &mut kernel, &mut user) }.map_err(|_| STALE)?;
    ((u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime))
        .checked_add(DOTNET_FILETIME_OFFSET).ok_or(STALE)
}

fn image_path(process: &Process) -> Result<String, &'static str> {
    let mut image = vec![0u16; PATH_LIMIT];
    let mut length = image.len() as u32;
    // SAFETY: length is initialized to the writable buffer capacity.
    unsafe { QueryFullProcessImageNameW(process.0, PROCESS_NAME_WIN32, PWSTR(image.as_mut_ptr()), &mut length) }.map_err(|_| STALE)?;
    let image = String::from_utf16(image.get(..length as usize).ok_or(STALE)?).map_err(|_| STALE)?;
    if !Path::new(&image).is_absolute() || image.contains('\0') { return Err(STALE); }
    Ok(image)
}

fn packet_identity(process: &Process, aumid: bool) -> Result<String, &'static str> {
    let mut count = 0;
    let read = |count: &mut u32, value| {
        // SAFETY: every output is either the initial null query or a counted,
        // live buffer, with the handle retained throughout.
        unsafe {
            if aumid { GetApplicationUserModelId(process.0, count, value) }
            else { GetPackageFamilyName(process.0, count, value) }
        }
    };
    let status = read(&mut count, None);
    // APPMODEL_ERROR_NO_PACKAGE / APPMODEL_ERROR_NO_APPLICATION.
    if matches!(status.0, 15700 | 15703) { return Ok(String::new()); }
    if status != ERROR_INSUFFICIENT_BUFFER || !(2..=4096).contains(&count) { return Err(STALE); }
    let mut text = vec![0u16; count as usize];
    if read(&mut count, Some(PWSTR(text.as_mut_ptr()))) != ERROR_SUCCESS { return Err(STALE); }
    let text = text.get(..count as usize).and_then(|value| value.strip_suffix(&[0])).ok_or(STALE)?;
    if text.contains(&0) { return Err(STALE); }
    String::from_utf16(text).map_err(|_| STALE)
}

fn family_and_app(process: &Process) -> Result<(String, String), &'static str> {
    let family = packet_identity(process, false)?;
    let app = if family.is_empty() { String::new() } else { packet_identity(process, true)? };
    Ok((family, app))
}

fn verify_process(process: &Process, expected: &ProcessIdentity) -> Result<(), &'static str> {
    let (family, app) = family_and_app(process)?;
    if !process_alive(process)
        || creation_ticks(process)?.to_string() != expected.process_started_at
        || !image_path(process)?.eq_ignore_ascii_case(&expected.executable_path)
        || !family.eq_ignore_ascii_case(&expected.package_family)
        || !app.eq_ignore_ascii_case(&expected.application_id)
    {
        return Err(STALE);
    }
    Ok(())
}

fn open_process(pid: u32) -> Result<Process, &'static str> {
    // SAFETY: no access other than identity queries and nonblocking liveness;
    // the process handle is not inherited.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid) }
        .map(Process).map_err(|_| STALE)
}

fn visible_root(hwnd: HWND) -> Result<(), &'static str> {
    let mut cloaked: u32 = 0;
    // SAFETY: Win32 validates the HWND. The DWM attribute writes a DWORD.
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool()
            || GetAncestor(hwnd, GA_ROOT) != hwnd
        { return Err(STALE); }
        DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&mut cloaked as *mut u32).cast(), size_of::<u32>() as u32)
            .map_err(|_| STALE)?;
    }
    if cloaked != 0 { return Err(STALE); }
    Ok(())
}

fn descendants(root: HWND) -> Result<Vec<HWND>, &'static str> {
    unsafe extern "system" fn collect(window: HWND, data: LPARAM) -> BOOL {
        // SAFETY: used synchronously by the enclosing EnumChildWindows call.
        let windows = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        windows.push(window);
        BOOL(i32::from(windows.len() < DESCENDANT_LIMIT))
    }
    let mut windows = Vec::with_capacity(DESCENDANT_LIMIT);
    // SAFETY: callback and vector outlive the synchronous enumeration.
    let _ = unsafe { EnumChildWindows(Some(root), Some(collect), LPARAM(&mut windows as *mut Vec<HWND> as isize)) };
    if windows.len() >= DESCENDANT_LIMIT { return Err(STALE); }
    Ok(windows)
}

struct OwnedTarget<'a> {
    expected: &'a WindowIdentity,
    hwnd: HWND,
    owner: Process,
    content: Option<(HWND, Process)>,
}

impl<'a> OwnedTarget<'a> {
    fn open(expected: &'a WindowIdentity) -> Result<Self, &'static str> {
        let hwnd = parse_handle(&expected.window_id)?;
        visible_root(hwnd)?;
        if window_pid(hwnd)? != expected.process.process_id { return Err(STALE); }
        let owner = open_process(expected.process.process_id)?;
        let os_host = Path::new(&image_path(&owner)?).file_name()
            .and_then(|name| name.to_str()).is_some_and(|name| name.eq_ignore_ascii_case("ApplicationFrameHost.exe"));
        let content = match (os_host, expected.content.as_deref()) {
            (false, None) => None,
            (true, Some(child)) if child.content.is_none() && child.process.process_id != expected.process.process_id
                && !child.process.package_family.is_empty() => {
                Some((parse_handle(&child.window_id)?, open_process(child.process.process_id)?))
            }
            _ => return Err(STALE),
        };
        let target = Self { expected, hwnd, owner, content };
        target.verify()?;
        Ok(target)
    }

    fn verify(&self) -> Result<(), &'static str> {
        visible_root(self.hwnd)?;
        verify_process(&self.owner, &self.expected.process)?;
        if window_pid(self.hwnd)? != self.expected.process.process_id { return Err(STALE); }
        if let (Some((window, content)), Some(expected)) = (&self.content, self.expected.content.as_deref()) {
            verify_process(content, &expected.process)?;
            if window_pid(*window)? != expected.process.process_id { return Err(STALE); }
            let mut observed = false;
            let mut visited = BTreeSet::new();
            for child in descendants(self.hwnd)? {
                // SAFETY: window values were returned by synchronous Win32 enumeration.
                if !unsafe { IsWindowVisible(child).as_bool() && GetAncestor(child, GA_ROOT) == self.hwnd } { continue; }
                let pid = window_pid(child)?;
                if pid == self.expected.process.process_id { continue; }
                if child == *window { observed = true; }
                if visited.insert(pid) {
                    let known = open_process(pid)?;
                    let (family, app) = family_and_app(&known)?;
                    if !process_alive(&known) || family.is_empty()
                        || !family.eq_ignore_ascii_case(&expected.process.package_family)
                        || !app.eq_ignore_ascii_case(&expected.process.application_id)
                    { return Err(STALE); }
                }
            }
            if !observed { return Err(STALE); }
        }
        Ok(())
    }

    fn element_belongs(&self, element: &IUIAutomationElement) -> bool {
        // SAFETY: UIA validates the provider interface; this method reads only
        // identity metadata before permitting any element name or geometry.
        let Ok(pid) = (unsafe { element.CurrentProcessId() }) else { return false };
        let Ok(hwnd) = (unsafe { element.CurrentNativeWindowHandle() }) else { return false };
        let pid = u32::try_from(pid).ok();
        (pid == Some(self.expected.process.process_id)
            || pid.is_some_and(|value| self.expected.content.as_deref().is_some_and(|child| child.process.process_id == value)))
            && (hwnd.0.is_null() || unsafe { GetAncestor(hwnd, GA_ROOT) == self.hwnd })
    }

    fn visible_capture_bounds(&self) -> Result<RECT, &'static str> {
        self.verify()?;
        let mut bounds = RECT::default();
        // SAFETY: the same authorized HWND is checked before reading bounds.
        if unsafe { IsIconic(self.hwnd) }.as_bool() { return Err(UNAVAILABLE); }
        unsafe { GetWindowRect(self.hwnd, &mut bounds) }.map_err(|_| STALE)?;
        dimensions(bounds).ok_or(UNAVAILABLE)?;
        Ok(bounds)
    }
}

struct Apartment;
impl Apartment {
    fn open() -> Result<Self, &'static str> {
        // SAFETY: initialize WinRT and COM on the owner thread; Drop balances
        // both S_OK and S_FALSE. No interface is moved to a different thread.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| UNAVAILABLE)?;
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) { unsafe { RoUninitialize() }; }
}

struct PhysicalDpi(DPI_AWARENESS_CONTEXT);
impl PhysicalDpi {
    fn open() -> Result<Self, &'static str> {
        // SAFETY: thread-local setting; no global desktop changes.
        let old = unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        if old.0.is_null() { return Err(UNAVAILABLE); }
        Ok(Self(old))
    }
}
impl Drop for PhysicalDpi {
    fn drop(&mut self) { let _ = unsafe { SetThreadDpiAwarenessContext(self.0) }; }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Geometry {
    display_id: String,
    x: i32, y: i32, width: i32, height: i32, center_x: i32, center_y: i32,
    #[serde(skip)]
    fully_on_display: bool,
}

fn dimensions(rect: RECT) -> Option<(i32, i32)> {
    let width = rect.right.checked_sub(rect.left)?;
    let height = rect.bottom.checked_sub(rect.top)?;
    (width > 0 && height > 0).then_some((width, height))
}

fn geometry(rect: RECT) -> Option<Geometry> {
    let (width, height) = dimensions(rect)?;
    let center = POINT { x: rect.left.checked_add(width / 2)?, y: rect.top.checked_add(height / 2)? };
    // SAFETY: Win32 filters using validated rect dimensions; no device data is read.
    let mut monitor = unsafe { MonitorFromPoint(center, MONITOR_DEFAULTTONULL) };
    if monitor.0.is_null() { monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) }; }
    geometry_on(rect, monitor)
}

fn geometry_on(rect: RECT, monitor: HMONITOR) -> Option<Geometry> {
    let (width, height) = dimensions(rect)?;
    let center = POINT { x: rect.left.checked_add(width / 2)?, y: rect.top.checked_add(height / 2)? };
    let (display_id, monitor) = monitor_info(monitor)?;
    let (display_width, display_height) = dimensions(monitor)?;
    Some(Geometry { display_id, x: rect.left.checked_sub(monitor.left)?, y: rect.top.checked_sub(monitor.top)?,
        width, height, center_x: center.x.checked_sub(monitor.left)?.clamp(0, display_width - 1),
        center_y: center.y.checked_sub(monitor.top)?.clamp(0, display_height - 1),
        fully_on_display: rect.left >= monitor.left && rect.right <= monitor.right
            && rect.top >= monitor.top && rect.bottom <= monitor.bottom })
}

fn monitor_info(monitor: HMONITOR) -> Option<(String, RECT)> {
    if monitor.0.is_null() { return None; }
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: the first field is MONITORINFO; cbSize truthfully permits the
    // API to fill the full extended structure including its display name.
    if !unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()) }.as_bool() { return None; }
    let length = info.szDevice.iter().position(|&c| c == 0)?;
    let display_id = String::from_utf16(&info.szDevice[..length]).ok()?;
    Some((display_id, info.monitorInfo.rcMonitor))
}

fn clean(value: String, max: usize) -> String {
    let mut used = 0;
    value.trim().chars().take_while(|c| {
        used += c.len_utf16();
        used <= max
    }).collect()
}

const ROLES: [&str; 41] = [
    "Button", "Calendar", "CheckBox", "ComboBox", "Edit", "Hyperlink", "Image", "ListItem", "List",
    "Menu", "MenuBar", "MenuItem", "ProgressBar", "RadioButton", "ScrollBar", "Slider", "Spinner",
    "StatusBar", "Tab", "TabItem", "Text", "ToolBar", "ToolTip", "Tree", "TreeItem", "Custom",
    "Group", "Thumb", "DataGrid", "DataItem", "Document", "SplitButton", "Window", "Pane", "Header",
    "HeaderItem", "Table", "TitleBar", "Separator", "SemanticZoom", "AppBar",
];

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Element {
    target_id: String,
    source: &'static str,
    role: &'static str,
    name: String,
    automation_id: String,
    class_name: String,
    enabled: bool,
    #[serde(flatten)]
    geometry: Geometry,
    patterns: Vec<&'static str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct WindowSummary {
    title: String,
    process_name: String,
    process_id: u32,
    class_name: String,
    display_id: Option<String>,
}

fn uia_element(element: &IUIAutomationElement, ordinal: usize) -> Option<Element> {
    // SAFETY: caller already verified the element is in the authorized window
    // and held process; this is metadata-only (never a Value getter or input).
    unsafe {
        if element.CurrentIsOffscreen().ok()?.as_bool() || element.CurrentIsPassword().ok()?.as_bool() { return None; }
        let geometry = geometry(element.CurrentBoundingRectangle().ok()?)?;
        let name = clean(element.CurrentName().ok()?.to_string(), 500);
        let automation_id = clean(element.CurrentAutomationId().ok()?.to_string(), 300);
        if name.is_empty() && automation_id.is_empty() { return None; }
        let role = element.CurrentControlType().ok()?.0.checked_sub(50000).and_then(|value| usize::try_from(value).ok())
            .and_then(|index| ROLES.get(index)).copied().unwrap_or("Custom");
        let patterns = [
            ("invoke", UIA_InvokePatternId), ("selection", UIA_SelectionItemPatternId),
            ("toggle", UIA_TogglePatternId), ("expand", UIA_ExpandCollapsePatternId), ("value", UIA_ValuePatternId),
        ].into_iter().filter_map(|(key, id)| element.GetCurrentPattern(id).ok().map(|_| key)).collect();
        Some(Element { target_id: format!("uia_{}", ordinal + 1), source: "uia", role, name, automation_id,
            class_name: clean(element.CurrentClassName().ok()?.to_string(), 300),
            enabled: element.CurrentIsEnabled().ok()?.as_bool(), geometry, patterns })
    }
}

fn before_deadline(deadline: Instant, canceled: &impl Fn() -> bool) -> Result<(), &'static str> {
    if canceled() { return Err("CANCELLED"); }
    if Instant::now() >= deadline { return Err(TIMEOUT); }
    Ok(())
}

fn bounded_automation() -> Result<IUIAutomation, &'static str> {
    // SAFETY: Microsoft CUIAutomation8, same-thread initialized apartment.
    let automation: IUIAutomation = unsafe { CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) }
        .map_err(|_| UNAVAILABLE)?;
    let bounded = automation.cast::<IUIAutomation2>().map_err(|_| UNAVAILABLE)?;
    // Separate from the whole effect deadline: Windows provider calls are
    // limited individually and the owning Job enforces the outer deadline.
    unsafe {
        bounded.SetConnectionTimeout(500).map_err(|_| UNAVAILABLE)?;
        bounded.SetTransactionTimeout(500).map_err(|_| UNAVAILABLE)?;
        bounded.SetAutoSetFocus(false).map_err(|_| UNAVAILABLE)?;
    }
    Ok(automation)
}

fn uia(target: &OwnedTarget<'_>, max: usize, deadline: Instant, canceled: &impl Fn() -> bool)
    -> Result<(WindowSummary, Vec<Element>, bool), &'static str>
{
    if !(1..=ELEMENT_LIMIT).contains(&max) { return Err("INVALID_TOOL_ARGUMENTS"); }
    before_deadline(deadline, canceled)?;
    target.verify()?;
    let automation = bounded_automation()?;
    // No GetRootElement / desktop tree: only the admitted root window.
    let root = unsafe { automation.ElementFromHandle(target.hwnd) }.map_err(|_| STALE)?;
    if !target.element_belongs(&root) { return Err(STALE); }
    let summary = unsafe {
        WindowSummary {
            title: clean(root.CurrentName().map_err(|_| STALE)?.to_string(), 500),
            process_name: Path::new(&target.expected.process.executable_path).file_stem().and_then(|name| name.to_str())
                .map_or_else(String::new, |value| clean(value.to_owned(), 200)),
            process_id: target.expected.process.process_id,
            class_name: clean(root.CurrentClassName().map_err(|_| STALE)?.to_string(), 300),
            display_id: root.CurrentBoundingRectangle().ok().and_then(geometry).map(|value| value.display_id),
        }
    };
    let walker = unsafe { automation.ControlViewWalker() }.map_err(|_| UNAVAILABLE)?;
    let mut parents = VecDeque::from([root]);
    let mut elements = Vec::with_capacity(max);
    let mut visited = 0;
    let limit = (max * 8).max(256);
    while elements.len() < max && visited < limit {
        let Some(parent) = parents.pop_front() else { break };
        before_deadline(deadline, canceled)?;
        let mut child = unsafe { walker.GetFirstChildElement(&parent) }.ok();
        while let Some(node) = child {
            before_deadline(deadline, canceled)?;
            visited += 1;
            if target.element_belongs(&node) {
                if let Some(row) = uia_element(&node, elements.len()) { elements.push(row); }
                parents.push_back(node.clone());
            }
            if visited >= limit || elements.len() == max { break; }
            child = unsafe { walker.GetNextSiblingElement(&node) }.ok();
        }
    }
    before_deadline(deadline, canceled)?;
    target.verify()?;
    Ok((summary, elements, !parents.is_empty() || visited >= limit))
}

mod capture;
pub(crate) mod targets;
pub(crate) mod input;
pub(crate) mod keyboard;
pub(crate) mod pointer;
mod visual;
mod visual_wait;
pub(crate) use visual::{VisualAction, visual};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Perception { Auto, Hybrid, #[serde(rename = "semantic")] Uia }

/// Only the existing authenticated turn can accept/publicize this result.
/// Session-scoped IDs and dedup stay with the coordinator; the PNG is separate
/// so the receiver must apply its actual installed transport envelope limit.
pub(crate) struct Observation {
    pub semantic: serde_json::Value,
    pub png: Option<Vec<u8>>,
}

fn overlap(a: &Geometry, b: &Geometry) -> bool {
    if a.display_id != b.display_id { return false; }
    let (ax, ay, aw, ah) = (f64::from(a.x), f64::from(a.y), f64::from(a.width), f64::from(a.height));
    let (bx, by, bw, bh) = (f64::from(b.x), f64::from(b.y), f64::from(b.width), f64::from(b.height));
    let intersection = ((ax + aw).min(bx + bw) - ax.max(bx)).max(0.0)
        * ((ay + ah).min(by + bh) - ay.max(by)).max(0.0);
    intersection > 0.1 * (aw * ah + bw * bh - intersection)
}

fn observe_held(
    app: &str,
    target: &OwnedTarget<'_>,
    display: Option<&str>,
    perception: Perception,
    max: usize,
    deadline: Instant,
    canceled: &impl Fn() -> bool,
    recheck: &mut dyn FnMut() -> Result<(), &'static str>,
) -> Result<Observation, &'static str> {
    let mut provider = capture::Series::default();
    let uia_limit = if matches!(perception, Perception::Hybrid) { (max * 4 / 5).max(1) } else { max };
    let (summary, mut elements, truncated) = match uia(target, uia_limit, deadline, canceled) {
        Ok((summary, rows, truncated)) => (Some(summary), rows, truncated),
        Err(UNAVAILABLE) => (None, Vec::new(), false),
        Err(error) => return Err(error),
    };
    recheck()?;
    let mut pixels = None;
    let mut ocr_available = capture::ocr_available();
    let mut ocr_reason = None;
    let mut pixel_provenance = None;
    let mut png = None;
    if ocr_available && (matches!(perception, Perception::Hybrid)
        || (matches!(perception, Perception::Auto) && elements.is_empty()))
    {
        let captured = provider.sample(target, deadline, canceled, recheck)?;
        captured.verify(target, display)?;
        match capture::ocr(&captured, max, deadline, canceled) {
            Ok(rows) => {
                for row in rows {
                    if elements.len() >= max { break; }
                    if !elements.iter().any(|existing| overlap(&existing.geometry, &row.geometry)) {
                        elements.push(row);
                    }
                }
            }
            Err(error @ (STALE | TIMEOUT | "CANCELLED" | "COMPUTER_APP_CAPTURE_UNAVAILABLE")) => return Err(error),
            Err(_) => { ocr_available = false; ocr_reason = Some("Native Windows OCR could not read this frame."); }
        }
        pixels = Some(captured);
    }
    if elements.is_empty() {
        let captured = match pixels.take() {
            Some(captured) => captured,
            None => provider.sample(target, deadline, canceled, recheck)?,
        };
        captured.verify(target, display)?;
        pixel_provenance = Some(captured.provenance_on(app, target, display)?);
        png = Some(captured.png(deadline, canceled)?);
    } else if elements.iter().any(|element| element.source == "ocr") {
        pixel_provenance = Some(pixels.as_ref().ok_or(UNAVAILABLE)?.provenance_on(app, target, display)?);
    }
    for (ordinal, element) in elements.iter_mut().enumerate() { element.target_id = format!("e{}", ordinal + 1); }
    before_deadline(deadline, canceled)?;
    target.verify()?;
    let semantic = serde_json::json!({
        "perception":perception, "semanticAvailable":!elements.is_empty(), "count":elements.len(),
        "window":summary, "elements":elements, "truncated":truncated, "capture":pixel_provenance,
        "ocrAvailable":ocr_available, "ocrReason":ocr_reason, "engine":"windows-uia"
    });
    Ok(Observation { semantic, png })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    // Exercise the same entry point and admission order as the private owner.
    fn observe(
        app: &str, expected: &WindowIdentity, display: Option<&str>, perception: Perception,
        max: usize, deadline: Instant, canceled: impl Fn() -> bool,
    ) -> Result<Observation, &'static str> {
        visual(app, expected, display, VisualAction::Observe { perception, max },
            deadline, canceled, &mut || Ok(()), &mut || Ok(()))
    }

    #[test]
    fn rejects_forged_identity_and_expired_effect_before_pixels() {
        let forged = WindowIdentity { window_id: "0".into(), content: None, process: ProcessIdentity {
            process_id: 0, process_started_at: "1".into(), executable_path: r"C:\fixture.exe".into(),
            package_family: String::new(), application_id: String::new(),
        }};
        assert!(matches!(OwnedTarget::open(&forged), Err(STALE)));
        assert!(matches!(before_deadline(Instant::now(), &|| false), Err(TIMEOUT)));
        assert!(matches!(before_deadline(Instant::now() + Duration::from_secs(1), &|| true), Err("CANCELLED")));
    }

    use windows::{
        Win32::{
            Foundation::{E_FAIL, WPARAM},
            Graphics::{
                Dwm::DwmFlush,
                Gdi::{
                    ANTIALIASED_QUALITY, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLIP_DEFAULT_PRECIS,
                    ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW,
                    DEFAULT_CHARSET, DIB_RGB_COLORS, DeleteDC, DeleteObject, FW_BOLD, GdiFlush,
                    HBITMAP, HGDIOBJ, OUT_DEFAULT_PRECIS, PatBlt, SelectObject, TextOutW,
                    UpdateWindow, WHITENESS,
                },
            },
            UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, GetWindowDisplayAffinity,
                IMAGE_BITMAP, MSG, PM_REMOVE, PeekMessageW, STM_GETIMAGE, STM_SETIMAGE,
                SW_SHOWMINNOACTIVE, SendMessageW, SetWindowDisplayAffinity, ShowWindow,
                TranslateMessage, WDA_EXCLUDEFROMCAPTURE, WDA_NONE, WINDOW_EX_STYLE, WINDOW_STYLE,
                WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WindowFromPoint,
            },
        },
        core::{Error, w},
    };

    const MARKER_SIZE: (i32, i32) = (320, 80);
    // STATIC windows without SS_NOTIFY return HTTRANSPARENT to
    // WM_NCHITTEST, even when their pixels really cover the target.
    const FIXTURE_SS_NOTIFY: WINDOW_STYLE = WINDOW_STYLE(0x0100);

    struct FixtureWindow(HWND);
    impl Drop for FixtureWindow {
        fn drop(&mut self) { let _ = unsafe { DestroyWindow(self.0) }; }
    }

    struct FixtureBitmap(HBITMAP);
    impl Drop for FixtureBitmap {
        fn drop(&mut self) { let _ = unsafe { DeleteObject(HGDIOBJ(self.0.0)) }; }
    }

    fn painted_marker(text: &str) -> windows::core::Result<FixtureBitmap> {
        let (width, height) = MARKER_SIZE;
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                // No alpha: the static control shares the original bitmap.
                biBitCount: 24,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let text: Vec<u16> = text.encode_utf16().collect();
        // SAFETY: paint only the new test-owned offscreen DIB. This uses
        // neither a window/screen DC nor any captured desktop pixels.
        unsafe {
            let bitmap = FixtureBitmap(CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0)?);
            let dc = CreateCompatibleDC(None);
            if dc.0.is_null() { return Err(Error::new(E_FAIL, "fixture memory DC creation failed")); }
            let font = CreateFontW(-34, 0, 0, 0, FW_BOLD.0 as i32, 0, 0, 0, DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Arial"));
            let old_bitmap = SelectObject(dc, HGDIOBJ(bitmap.0.0));
            let old_font = SelectObject(dc, HGDIOBJ(font.0));
            let selected = |object: HGDIOBJ| !object.0.is_null() && object.0 as isize != -1;
            let drawn = selected(old_bitmap) && selected(old_font)
                && PatBlt(dc, 0, 0, width, height, WHITENESS).as_bool()
                && TextOutW(dc, 10, 12, &text).as_bool()
                && GdiFlush().as_bool();
            let draw_error = (!drawn).then(|| Error::new(E_FAIL, "fixture raster marker paint failed"));
            if selected(old_font) { let _ = SelectObject(dc, old_font); }
            if selected(old_bitmap) { let _ = SelectObject(dc, old_bitmap); }
            let _ = DeleteDC(dc);
            if !font.0.is_null() { let _ = DeleteObject(HGDIOBJ(font.0)); }
            if let Some(error) = draw_error { return Err(error); }
            Ok(bitmap)
        }
    }

    fn show_marker(parent: HWND, bitmap: &FixtureBitmap) -> windows::core::Result<FixtureWindow> {
        // SAFETY: the caller holds the private fixture window and the
        // borrowed bitmap until this control is destroyed on its UI thread.
        unsafe {
            let control = FixtureWindow(CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""),
                WS_CHILD | WS_VISIBLE | FIXTURE_SS_NOTIFY | WINDOW_STYLE(0x0e), // SS_BITMAP
                20, 100, MARKER_SIZE.0, MARKER_SIZE.1, Some(parent), None, None, None)?);
            let kind = Some(WPARAM(IMAGE_BITMAP.0 as usize));
            let _ = SendMessageW(control.0, STM_SETIMAGE, kind, Some(LPARAM(bitmap.0.0 as isize)));
            if SendMessageW(control.0, STM_GETIMAGE, kind, None).0 != bitmap.0.0 as isize {
                return Err(Error::new(E_FAIL, "fixture bitmap attachment did not round trip"));
            }
            Ok(control)
        }
    }

    fn assert_fresh_ocr(
        observed: &Observation, pin: &WindowIdentity, own: &str, unrelated: &str,
    ) {
        let content = &observed.semantic;
        assert_eq!(content["ocrAvailable"], true, "WinRT OCR must be available");
        let capture = &content["capture"];
        assert_eq!(capture["scope"], "app-window");
        assert_eq!(capture["method"], "windows-graphics-capture", "no PrintWindow substitution");
        assert_eq!(capture["freshness"], "fresh-compositor-frame");
        assert_eq!(capture["boundsSource"], "dwm-extended-frame");
        assert_eq!(capture["windowId"].as_str(), Some(pin.window_id.as_str()));
        assert_eq!(capture["processId"].as_u64(), Some(u64::from(pin.process.process_id)));
        assert_eq!(capture["processStartedAt"].as_str(), Some(pin.process.process_started_at.as_str()));
        assert!(capture["fallbackReason"].is_null());
        let requested = capture["requestQpc100ns"].as_i64().expect("QPC request");
        let delivered = capture["frameQpc100ns"].as_i64().expect("QPC compositor frame");
        assert!(requested > 0 && delivered >= requested, "frame must be at or after request");
        let lines = content["elements"].as_array().expect("native semantic rows");
        let contains = |row: &serde_json::Value, marker: &str| {
            row["name"].as_str().is_some_and(|name| {
                let letters: String = name.chars().filter(char::is_ascii_alphabetic)
                    .map(|c| c.to_ascii_uppercase()).collect();
                letters.contains(marker)
            })
        };
        assert!(lines.iter().any(|row| row["source"] == "ocr" && contains(row, own)),
            "the raster-only target marker must come from native OCR, not UIA");
        assert!(!lines.iter().any(|row| contains(row, unrelated)),
            "the neighboring fixture marker must not enter the target observation");
        assert!(observed.png.is_none(), "semantic OCR must not publish a raw bitmap");
    }

    fn assert_owned_visuals(pin: &WindowIdentity, stale: &WindowIdentity) {
        use base64::{Engine, engine::general_purpose::STANDARD};
        use std::cell::Cell;

        let starts = Cell::new(0);
        let run = |target: &WindowIdentity, action: VisualAction<'_>, display: Option<&str>,
                   check: &mut dyn FnMut() -> Result<(), &'static str>| {
            visual("relai-test", target, display, action, Instant::now() + Duration::from_secs(7),
                || false, &mut || { starts.set(starts.get() + 1); Ok(()) }, check)
                .and_then(Observation::into_host_value)
        };
        assert!(matches!(run(stale, VisualAction::Screenshot, None, &mut || Ok(())), Err(STALE)));
        assert_eq!(starts.get(), 0, "a stale process cannot admit an effect");
        assert!(matches!(run(pin, VisualAction::Screenshot, None, &mut || Err("REVOKED")), Err("REVOKED")));
        assert_eq!(starts.get(), 1, "a revoked request must not retry");

        let screenshot = run(pin, VisualAction::Screenshot, None, &mut || Ok(())).expect("owner screenshot");
        let provenance = &screenshot["capture"];
        assert_eq!(provenance["scope"], "app-window");
        assert_eq!(provenance["windowId"], pin.window_id);
        assert_eq!(provenance["processId"], pin.process.process_id);
        assert_eq!(provenance["processStartedAt"], pin.process.process_started_at);
        assert_eq!(provenance["method"], "windows-graphics-capture");
        let image = &screenshot["image"];
        assert_eq!(&image["provenance"], provenance);
        assert_eq!(image["mimeType"], "image/png");
        let png = STANDARD.decode(image["data"].as_str().unwrap()).expect("canonical image");
        assert!(png.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_eq!(image["bytes"], png.len());
        assert_eq!(image["width"], u32::from_be_bytes(png[16..20].try_into().unwrap()));
        assert_eq!(image["height"], u32::from_be_bytes(png[20..24].try_into().unwrap()));
        let display = Some(provenance["displayId"].as_str().expect("capture display"));
        // An inert synthetic previous frame. Only a session-held key is
        // accepted here, never a public observation ID or client digest.
        let past = visual_wait::image_key(b"older fixture frame", &pin.window_id, pin.process.process_id,
            &pin.process.process_started_at, display.unwrap(), (0, 0, 1, 1)).unwrap();
        let changed = run(pin, VisualAction::WaitForChange {
            timeout_ms: 1500, poll_ms: 50, previous: Some(&past),
        }, display, &mut || Ok(())).expect("fresh change from the pinned target");
        let stable = run(pin, VisualAction::WaitForStable {
            timeout_ms: 2000, poll_ms: 50, stable_ms: 100,
        }, display, &mut || Ok(())).expect("stable pinned target");
        assert_eq!(stable["stable"], true);
        assert_eq!(stable["stableMs"], 100);
        assert!(stable["durationMs"].as_u64().unwrap() >= 100);
        for result in [&changed, &stable] {
            assert_eq!(result["capture"]["windowId"], pin.window_id);
            assert_eq!(result["capture"]["method"], provenance["method"]);
            assert_eq!(result["capture"]["displayId"], provenance["displayId"]);
            assert_eq!(result["capture"], result["image"]["provenance"]);
            assert!(result["capture"]["frameQpc100ns"].as_i64().unwrap()
                > provenance["frameQpc100ns"].as_i64().unwrap());
        }
        assert_eq!(starts.get(), 4, "one effect admission per request, not per poll");
    }

    /// Exercises both native perception paths against the original owned,
    /// overlapping two-window fixture; never observes a desktop or other app.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn owned_control_view_preserves_root_and_rejects_stale_identity() {
        use std::{sync::mpsc, thread};
        use windows::Win32::UI::WindowsAndMessaging::{GetDlgItem, GetWindowTextW, HMENU};
        const EDIT_ID: i32 = 42;
        let (show, ready) = mpsc::sync_channel(1);
        let (close, closing) = mpsc::channel();
        let worker = thread::spawn(move || -> windows::core::Result<()> {
            // Marker strings exist only as raster pixels in otherwise unnamed
            // image controls. Keep those DIBs alive after their HWNDs.
            let app_bitmap = painted_marker("TARGET ALPHA")?;
            let other_bitmap = painted_marker("FOREIGN BRAVO")?;
            // SAFETY: both windows and their children are owned by this thread;
            // only the synthetic EDIT in the pinned target may be written.
            // No desktop-wide keyboard or pointer input is synthesized.
            unsafe {
                let app = FixtureWindow(CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("RelAI owned Observe fixture"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE | FIXTURE_SS_NOTIFY, 50, 70, 640, 320, None, None, None, None)?);
                let other = FixtureWindow(CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("RelAI unrelated Observe fixture"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE | FIXTURE_SS_NOTIFY, 360, 210, 450, 300, None, None, None, None)?);
                CreateWindowExW(WINDOW_EX_STYLE(0), w!("BUTTON"), w!("APPONLY"),
                    WS_CHILD | WS_VISIBLE, 20, 20, 190, 65, Some(app.0), None, None, None)?;
                CreateWindowExW(WINDOW_EX_STYLE(0), w!("BUTTON"), w!("OTHERONLY"),
                    WS_CHILD | WS_VISIBLE, 20, 20, 190, 65, Some(other.0), None, None, None)?;
                // Same process, class, control ID and text, but different HWND roots.
                // Neither can overlap either of the OCR markers below.
                for root in [app.0, other.0] {
                    CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), w!("0"),
                        WS_CHILD | WS_VISIBLE, 235, 22, 110, 28, Some(root),
                        Some(HMENU(EDIT_ID as usize as *mut c_void)), None, None)?;
                }
                let app_marker = show_marker(app.0, &app_bitmap)?;
                let other_marker = show_marker(other.0, &other_bitmap)?;
                let _ = UpdateWindow(app.0);
                let _ = UpdateWindow(other.0);
                let _ = UpdateWindow(app_marker.0);
                let _ = UpdateWindow(other_marker.0);
                if !GdiFlush().as_bool() { return Err(Error::new(E_FAIL, "fixture GDI flush failed")); }
                DwmFlush()?;
                // Require actual occlusion at the second marker, not merely
                // overlapping window rectangles with no z-order witness.
                let mut point = POINT { x: 100, y: 35 };
                let mut target_bounds = RECT::default();
                GetWindowRect(app.0, &mut target_bounds)?;
                if !ClientToScreen(other_marker.0, &mut point).as_bool() {
                    return Err(Error::new(E_FAIL, "fixture marker point could not be mapped"));
                }
                if !(target_bounds.left..target_bounds.right).contains(&point.x)
                    || !(target_bounds.top..target_bounds.bottom).contains(&point.y)
                {
                    return Err(Error::new(E_FAIL, "fixture marker point is outside the target window"));
                }
                if GetAncestor(WindowFromPoint(point), GA_ROOT) != other.0 {
                    return Err(Error::new(E_FAIL, "fixture occluder was not above the target at the marker point"));
                }
                if show.send((app.0.0 as isize, other.0.0 as isize)).is_ok() {
                    let end = Instant::now() + Duration::from_secs(45);
                    while Instant::now() < end && matches!(closing.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                        let mut msg = MSG::default();
                        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                        thread::sleep(Duration::from_millis(5));
                    }
                }
            }
            Ok(())
        });
        let (window, other_window) = match ready.recv_timeout(Duration::from_secs(8)) {
            Ok(handles) => handles,
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                // The sender has gone away, so the worker is already
                // returning. Recover its actual setup failure rather than
                // replacing it with the readiness channel's symptom.
                match worker.join() {
                    Ok(Err(error)) => panic!("owned occluding fixture setup failed: {error}"),
                    Ok(Ok(())) => panic!("owned occluding fixture exited before readiness"),
                    Err(payload) => std::panic::resume_unwind(payload),
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => panic!("owned occluding fixture setup timed out"),
        };
        let pid = std::process::id();
        let process = open_process(pid).expect("fixture process");
        let (family, id) = family_and_app(&process).expect("fixture app model");
        let pin = WindowIdentity { window_id: window.to_string(), content: None, process: ProcessIdentity {
            process_id: pid, process_started_at: creation_ticks(&process).expect("fixture creation time").to_string(),
            executable_path: image_path(&process).expect("fixture image"), package_family: family, application_id: id,
        }};
        // Exercise real metadata and stale binding against only the already
        // owned fixture. A stale explicit HWND cannot broaden to other apps.
        let discover = |binding: Option<&WindowIdentity>| targets::list(
            Some(&pin.window_id), binding, Instant::now() + Duration::from_secs(5),
            &|| false, &mut || Ok(())).expect("owned target metadata");
        let listed = discover(None);
        assert_eq!(listed["truncated"], false);
        let candidates = listed["candidates"].as_array().expect("candidate rows");
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0]["windowId"], pin.window_id);
        assert_eq!(candidates[0]["processId"], pid);
        assert_eq!(candidates[0]["processStartedAt"], pin.process.process_started_at);
        assert_eq!(candidates[0]["executablePath"], pin.process.executable_path);
        assert!(candidates[0].get("image").is_none());
        let observed = observe("relai-test", &pin, None, Perception::Uia, 30,
            Instant::now() + Duration::from_secs(7), || false).expect("native ControlView");
        assert!(observed.png.is_none(), "real UIA result, not a pixel substitute");
        let elements = observed.semantic["elements"].as_array().expect("ControlView");
        assert!(elements.iter().any(|row| row["name"] == "APPONLY"));
        assert!(!elements.iter().any(|row| row["name"] == "OTHERONLY"));
        let mut stale = pin.clone();
        stale.process.process_started_at = "1".into();
        assert!(discover(Some(&stale))["candidates"].as_array().unwrap().is_empty());
        assert!(matches!(observe("relai-test", &stale, None, Perception::Uia, 30,
            Instant::now() + Duration::from_secs(1), || false), Err(STALE)));

        let mut second = pin.clone();
        second.window_id = other_window.to_string();
        let hybrid = |target: &WindowIdentity| observe("relai-test", target, None, Perception::Hybrid, 30,
            Instant::now() + Duration::from_secs(7), || false);
        assert_fresh_ocr(&hybrid(&second).expect("native OCR control on the occluder"),
            &second, "FOREIGNBRAVO", "TARGETALPHA");
        assert_fresh_ocr(&hybrid(&pin).expect("native OCR on the occluded target"),
            &pin, "TARGETALPHA", "FOREIGNBRAVO");
        assert_owned_visuals(&pin, &stale);

        let hwnd = parse_handle(&pin.window_id).expect("held fixture HWND");
        let edit = elements.iter().find(|row| row["role"] == "Edit" && row["enabled"] == true)
            .expect("the target exposes its enabled EDIT through native ControlView");
        let read_fixture = |window| {
            // SAFETY: read back only each still-owned fixture EDIT, independent
            // of the UIA implementation under test. Do not read any real app.
            unsafe {
                let child = GetDlgItem(Some(window), EDIT_ID).expect("owned fixture EDIT");
                assert_eq!(window_pid(child), Ok(pid));
                assert_eq!(GetAncestor(child, GA_ROOT), window);
                let mut text = [0u16; 16];
                let count = GetWindowTextW(child, &mut text);
                assert!(count > 0 && count < 15);
                String::from_utf16(&text[..count as usize]).expect("synthetic EDIT text")
            }
        };
        let neighbor = parse_handle(&second.window_id).expect("neighbor HWND");
        assert_eq!(read_fixture(hwnd), "0");
        assert_eq!(read_fixture(neighbor), "0");
        let writes = std::cell::Cell::new(0);
        let set = |target: &WindowIdentity, permitted: bool| {
            input::set_value(target, edit, 30, "17", Instant::now() + Duration::from_secs(5),
                &|| false, &mut || {
                    if !permitted { return Err("REVOKED"); }
                    writes.set(writes.get() + 1);
                    Ok(())
                }, &mut || Ok(()))
        };
        assert!(matches!(set(&stale, true), Err(STALE)));
        assert!(matches!(set(&pin, false), Err("REVOKED")));
        assert_eq!(writes.get(), 0);
        assert_eq!(read_fixture(hwnd), "0");
        let result = set(&pin, true).expect("owned, writable UIA ValuePattern");
        assert_eq!(writes.get(), 1);
        assert_eq!(result["targetId"], edit["targetId"]);
        assert_eq!(result["textLength"], 2);
        assert_eq!(result["method"], "uia-set-value");
        assert_eq!(read_fixture(hwnd), "17");
        assert_eq!(read_fixture(neighbor), "0", "same-PID decoy was not changed");

        // SAFETY: this is the exact same top-level HWND owned by our process;
        // the independent OS readback prevents accepting an unprotected test.
        unsafe {
            SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE).expect("protect exact fixture window");
            let mut affinity = 0;
            GetWindowDisplayAffinity(hwnd, &mut affinity).expect("read capture protection");
            assert_eq!(affinity, WDA_EXCLUDEFROMCAPTURE.0);
            assert!(matches!(hybrid(&pin), Err("COMPUTER_APP_CAPTURE_UNAVAILABLE")),
                "a protected target must not disclose pixels or retry another provider");
            SetWindowDisplayAffinity(hwnd, WDA_NONE).expect("clear fixture protection");
            let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
            assert!(IsIconic(hwnd).as_bool(), "OS must confirm the fixture is minimized");
        }
        assert!(matches!(hybrid(&pin), Err(STALE | UNAVAILABLE)),
            "a minimized target cannot supply a current app-window frame");
        let _ = close.send(());
        worker.join().expect("fixture join").expect("fixture destroy");
    }
}
