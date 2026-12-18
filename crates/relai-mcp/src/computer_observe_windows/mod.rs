//! Native, bounded Observe effect for an already authorized Windows target.
//! The existing host is responsible for action/session approvals and the Work
//! lease. A target receipt is checked against live OS identity at every effect
//! boundary. This module does not publish or open a transport.
use serde::{Deserialize, Serialize};
use std::{collections::{BTreeSet, VecDeque}, ffi::c_void, mem::size_of, path::Path, time::{Duration, Instant}};
use windows::{
    Win32::{
        Foundation::{CloseHandle, ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS, FILETIME, HANDLE, HWND, LPARAM, POINT, RECT, WAIT_TIMEOUT},
        Graphics::{Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute}, Gdi::{
            GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MONITORINFOEXW, MonitorFromPoint, MonitorFromRect,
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
    if monitor.0.is_null() { return None; }
    let mut info: MONITORINFOEXW = unsafe { std::mem::zeroed() };
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: the first field is MONITORINFO; cbSize truthfully permits the
    // API to fill the full extended structure including its display name.
    if !unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()) }.as_bool() { return None; }
    let length = info.szDevice.iter().position(|&c| c == 0)?;
    let display_id = String::from_utf16(&info.szDevice[..length]).ok()?;
    let monitor = info.monitorInfo.rcMonitor;
    let (display_width, display_height) = dimensions(monitor)?;
    Some(Geometry { display_id, x: rect.left.checked_sub(monitor.left)?, y: rect.top.checked_sub(monitor.top)?,
        width, height, center_x: center.x.checked_sub(monitor.left)?.clamp(0, display_width - 1),
        center_y: center.y.checked_sub(monitor.top)?.clamp(0, display_height - 1),
        fully_on_display: rect.left >= monitor.left && rect.right <= monitor.right
            && rect.top >= monitor.top && rect.bottom <= monitor.bottom })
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

fn uia(target: &OwnedTarget<'_>, max: usize, deadline: Instant, canceled: &impl Fn() -> bool)
    -> Result<(WindowSummary, Vec<Element>, bool), &'static str>
{
    if !(1..=ELEMENT_LIMIT).contains(&max) { return Err("INVALID_TOOL_ARGUMENTS"); }
    before_deadline(deadline, canceled)?;
    target.verify()?;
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

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Perception { Auto, Hybrid, Uia }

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

pub(crate) fn observe(
    app: &str,
    expected: &WindowIdentity,
    display: Option<&str>,
    perception: Perception,
    max: usize,
    deadline: Instant,
    canceled: impl Fn() -> bool,
) -> Result<Observation, &'static str> {
    if app.is_empty() || app.encode_utf16().count() > 240 || !app.chars().all(|c| !c.is_control())
        || !(1..=ELEMENT_LIMIT).contains(&max)
    { return Err("INVALID_TOOL_ARGUMENTS"); }
    let deadline = deadline.min(Instant::now() + Duration::from_secs(8));
    before_deadline(deadline, &canceled)?;
    let _apartment = Apartment::open()?;
    let _dpi = PhysicalDpi::open()?;
    let target = OwnedTarget::open(expected)?;
    let uia_limit = if matches!(perception, Perception::Hybrid) { (max * 4 / 5).max(1) } else { max };
    let (summary, mut elements, truncated) = match uia(&target, uia_limit, deadline, &canceled) {
        Ok((summary, rows, truncated)) => (Some(summary), rows, truncated),
        Err(UNAVAILABLE) => (None, Vec::new(), false),
        Err(error) => return Err(error),
    };
    let mut pixels = None;
    let mut ocr_available = capture::ocr_available();
    let mut ocr_reason = None;
    let mut pixel_provenance = None;
    let mut png = None;
    if ocr_available && (matches!(perception, Perception::Hybrid)
        || (matches!(perception, Perception::Auto) && elements.is_empty()))
    {
        let captured = capture::capture(&target, deadline, &canceled)?;
        captured.cap_display(display)?;
        match capture::ocr(&captured, max, deadline, &canceled) {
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
            None => capture::capture(&target, deadline, &canceled)?,
        };
        captured.cap_display(display)?;
        pixel_provenance = Some(captured.provenance(app, &target)?);
        png = Some(captured.png(deadline, &canceled)?);
    } else if elements.iter().any(|element| element.source == "ocr") {
        pixel_provenance = Some(pixels.as_ref().ok_or(UNAVAILABLE)?.provenance(app, &target)?);
    }
    for (ordinal, element) in elements.iter_mut().enumerate() { element.target_id = format!("e{}", ordinal + 1); }
    before_deadline(deadline, &canceled)?;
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

    /// Uses standard controls in an owned disposable two-window fixture, not
    /// a mock adapter or any pre-existing window on the test computer.
    #[test]
    #[ignore = "requires an interactive Windows desktop"]
    fn owned_control_view_preserves_root_and_rejects_stale_identity() {
        use std::{sync::mpsc, thread};
        use windows::{
            Win32::UI::WindowsAndMessaging::{
                CreateWindowExW, DestroyWindow, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW,
                TranslateMessage, WINDOW_EX_STYLE, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
            },
            core::w,
        };
        let (show, ready) = mpsc::sync_channel(1);
        let (close, closing) = mpsc::channel();
        let worker = thread::spawn(move || {
            // SAFETY: both windows and their children are standard controls
            // owned by this thread; the fixture never sends application input.
            unsafe {
                let app = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("RelAI owned Observe fixture"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE, 50, 70, 640, 320, None, None, None, None)?;
                let other = CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("RelAI unrelated Observe fixture"),
                    WS_OVERLAPPEDWINDOW | WS_VISIBLE, 360, 210, 450, 300, None, None, None, None)?;
                let result = (|| -> windows::core::Result<()> {
                    CreateWindowExW(WINDOW_EX_STYLE(0), w!("BUTTON"), w!("APPONLY"),
                        WS_CHILD | WS_VISIBLE, 20, 20, 190, 65, Some(app), None, None, None)?;
                    CreateWindowExW(WINDOW_EX_STYLE(0), w!("BUTTON"), w!("OTHERONLY"),
                        WS_CHILD | WS_VISIBLE, 20, 20, 190, 65, Some(other), None, None, None)?;
                    if show.send(app.0 as isize).is_ok() {
                        let end = Instant::now() + Duration::from_secs(20);
                        while Instant::now() < end && matches!(closing.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                            let mut msg = MSG::default();
                            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                                let _ = TranslateMessage(&msg);
                                DispatchMessageW(&msg);
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                    Ok(())
                })();
                let _ = DestroyWindow(other);
                let _ = DestroyWindow(app);
                result
            }
        });
        let window = ready.recv_timeout(Duration::from_secs(5)).expect("owned fixture");
        let pid = std::process::id();
        let process = open_process(pid).expect("fixture process");
        let (family, id) = family_and_app(&process).expect("fixture app model");
        let mut pin = WindowIdentity { window_id: window.to_string(), content: None, process: ProcessIdentity {
            process_id: pid, process_started_at: creation_ticks(&process).expect("fixture creation time").to_string(),
            executable_path: image_path(&process).expect("fixture image"), package_family: family, application_id: id,
        }};
        let observed = observe("relai-test", &pin, None, Perception::Uia, 30,
            Instant::now() + Duration::from_secs(7), || false).expect("native ControlView");
        pin.process.process_started_at = "1".into();
        assert!(matches!(observe("relai-test", &pin, None, Perception::Uia, 30,
            Instant::now() + Duration::from_secs(1), || false), Err(STALE)));
        let _ = close.send(());
        worker.join().expect("fixture join").expect("fixture destroy");
        assert!(observed.png.is_none(), "real UIA result, not a pixel substitute");
        let elements = observed.semantic["elements"].as_array().expect("ControlView");
        assert!(elements.iter().any(|row| row["name"] == "APPONLY"));
        assert!(!elements.iter().any(|row| row["name"] == "OTHERONLY"));
    }
}
