//! Metadata-only app selection for the authenticated Windows child. The
//! discovery receipt is not a grant: selectAppTarget and the session policy
//! still run before the separate, fully pinned visual or input request.
use super::*;
use serde_json::{Value, json};
use windows::Win32::{
    Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow},
    UI::WindowsAndMessaging::{EnumWindows, GetForegroundWindow},
};
use windows_sys::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};

const MAX_CANDIDATES: usize = 256;

// Version strings are used by the existing alias matcher AND the restrictive
// browser/terminal tiers. Only query the path obtained from the held process.
fn version_names(path: &str) -> Result<(String, String), &'static str> {
    let path: Vec<_> = path.encode_utf16().chain([0]).collect();
    // SAFETY: terminated local buffers; all lengths below are in bytes.
    let n = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), std::ptr::null_mut()) };
    if n == 0 {
        return Ok(Default::default());
    }
    if n > 1024 * 1024 {
        return Err(STALE);
    }
    let mut data = vec![0u32; n.div_ceil(4) as usize];
    if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, n, data.as_mut_ptr().cast()) } == 0 {
        return Err(STALE);
    }
    let query = |key: &str, unit: usize| -> Option<Vec<u16>> {
        let key: Vec<_> = key.encode_utf16().chain([0]).collect();
        let mut start = std::ptr::null_mut();
        let mut count = 0;
        // SAFETY: the API returns a borrowed pointer into the version block.
        // Validate its entire returned range before reading via the original
        // allocation; translations count bytes, text counts UTF-16 units.
        if unsafe { VerQueryValueW(data.as_ptr().cast(), key.as_ptr(), &mut start, &mut count) }
            == 0
        {
            return None;
        }
        let offset = (start as usize).checked_sub(data.as_ptr() as usize)?;
        let bytes = (count as usize).checked_mul(unit)?;
        if offset % 2 != 0 || bytes % 2 != 0 || offset.checked_add(bytes)? > n as usize {
            return None;
        }
        // SAFETY: the checked even slice lies entirely inside initialized data.
        Some(
            unsafe {
                std::slice::from_raw_parts(data.as_ptr().cast::<u16>().add(offset / 2), bytes / 2)
            }
            .to_owned(),
        )
    };
    let mut translations = Vec::new();
    if let Some(table) = query(r"\VarFileInfo\Translation", 1) {
        if table.len() > 256 {
            return Err(STALE);
        }
        translations.extend(table.chunks_exact(2).map(|pair| (pair[0], pair[1])));
    }
    translations.extend([(0x0409, 0x04b0), (0x0409, 0x04e4), (0x0409, 0)]);
    let read = |name: &str| {
        translations
            .iter()
            .find_map(|(lang, page)| {
                let raw = query(&format!(r"\StringFileInfo\{lang:04X}{page:04X}\{name}"), 2)?;
                let value = clean(String::from_utf16(raw.strip_suffix(&[0])?).ok()?, 200);
                (!value.is_empty()).then_some(value)
            })
            .unwrap_or_default()
    };
    Ok((read("ProductName"), read("FileDescription")))
}

fn identify(hwnd: HWND) -> Result<WindowIdentity, &'static str> {
    let pid = window_pid(hwnd)?;
    let handle = open_process(pid)?;
    let (package_family, application_id) = family_and_app(&handle)?;
    let process = ProcessIdentity {
        process_id: pid,
        process_started_at: creation_ticks(&handle)?.to_string(),
        executable_path: image_path(&handle)?,
        package_family,
        application_id,
    };
    if !process_alive(&handle) || window_pid(hwnd)? != pid {
        return Err(STALE);
    }
    Ok(WindowIdentity {
        window_id: (hwnd.0 as isize).to_string(),
        process,
        content: None,
    })
}

fn name_of(id: &WindowIdentity) -> Result<&str, &'static str> {
    Path::new(&id.process.executable_path)
        .file_stem()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .ok_or(STALE)
}

fn identity(hwnd: HWND) -> Result<WindowIdentity, &'static str> {
    visible_root(hwnd)?;
    let mut owner = identify(hwnd)?;
    if name_of(&owner)?.eq_ignore_ascii_case("ApplicationFrameHost") {
        for child in descendants(hwnd)? {
            // SAFETY: only visible descendants of this same top-level handle.
            if !unsafe { IsWindowVisible(child).as_bool() && GetAncestor(child, GA_ROOT) == hwnd }
                || window_pid(child)? == owner.process.process_id
            {
                continue;
            }
            let item = identify(child)?;
            if item.process.package_family.is_empty() {
                return Err(STALE);
            }
            if let Some(selected) = &owner.content {
                if selected.process.package_family != item.process.package_family
                    || selected.process.application_id != item.process.application_id
                {
                    return Err(STALE);
                }
            } else {
                owner.content = Some(Box::new(item));
            }
        }
        if owner.content.is_none() {
            return Err(STALE);
        }
    }
    Ok(owner)
}

fn process_row(id: &WindowIdentity, process: &Process) -> Result<Value, &'static str> {
    let p = &id.process;
    let (product, description) = version_names(&image_path(process)?)?;
    Ok(json!({
        "windowId":id.window_id, "processId":p.process_id, "processStartedAt":p.process_started_at,
        "executablePath":p.executable_path, "processName":name_of(id)?, "packageFamily":p.package_family,
        "applicationId":p.application_id, "productName":product, "fileDescription":description,
    }))
}

fn displays(
    hwnd: HWND,
    bounds: RECT,
    minimized: bool,
) -> Result<(String, Vec<String>), &'static str> {
    let device = |monitor| monitor_info(monitor).map(|(name, _)| name).ok_or(STALE);
    // SAFETY: querying display identity only; no pixels or screen DC.
    let nearest = device(unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) })?;
    let monitors = if !minimized && dimensions(bounds).is_some() {
        capture::intersecting_monitors(bounds)?
    } else {
        Vec::new()
    };
    let mut names = monitors
        .into_iter()
        .map(device)
        .collect::<Result<Vec<_>, _>>()?;
    if names.is_empty() {
        names.push(nearest.clone());
    }
    Ok((nearest, names))
}

fn candidate(automation: &IUIAutomation, id: &WindowIdentity) -> Result<Value, &'static str> {
    let target = OwnedTarget::open(id)?;
    let mut row = process_row(id, &target.owner)?;
    if let (Some(content), Some((_, process))) = (&id.content, &target.content) {
        row["content"] = process_row(content, process)?;
    }
    // SAFETY: a single verified top-level UIA element, never a desktop tree,
    // descendant content, Value getter, capture, focus or input.
    let root = unsafe { automation.ElementFromHandle(target.hwnd) }.map_err(|_| STALE)?;
    if !target.element_belongs(&root) {
        return Err(STALE);
    }
    let title = clean(
        unsafe { root.CurrentName() }
            .map_err(|_| STALE)?
            .to_string(),
        500,
    );
    let minimized = unsafe { IsIconic(target.hwnd) }.as_bool();
    let bounds = unsafe { root.CurrentBoundingRectangle() }.unwrap_or_default();
    let (display, displays) = displays(target.hwnd, bounds, minimized)?;
    row["title"] = json!(title);
    row["visible"] = json!(true);
    row["minimized"] = json!(minimized);
    row["foreground"] =
        json!(unsafe { GetAncestor(GetForegroundWindow(), GA_ROOT) } == target.hwnd);
    row["displayId"] = json!(display);
    row["displayIds"] = json!(displays);
    target.verify()?;
    Ok(row)
}

fn top_level() -> Result<Vec<HWND>, &'static str> {
    unsafe extern "system" fn add(hwnd: HWND, data: LPARAM) -> BOOL {
        // SAFETY: EnumWindows is synchronous; data points at our live vector.
        let roots = unsafe { &mut *(data.0 as *mut Vec<HWND>) };
        if unsafe { IsWindowVisible(hwnd).as_bool() } {
            roots.push(hwnd);
        }
        BOOL(i32::from(roots.len() <= MAX_CANDIDATES))
    }
    let mut roots = Vec::with_capacity(MAX_CANDIDATES + 1);
    // SAFETY: no callback escapes the call.
    let complete = unsafe { EnumWindows(Some(add), LPARAM(&mut roots as *mut Vec<HWND> as isize)) };
    if roots.len() > MAX_CANDIDATES {
        return Err("COMPUTER_APP_TARGET_AMBIGUOUS");
    }
    complete.map_err(|_| UNAVAILABLE)?;
    Ok(roots)
}

pub(crate) fn list(
    window_id: Option<&str>,
    binding: Option<&WindowIdentity>,
    deadline: Instant,
    canceled: &dyn Fn() -> bool,
    before: &mut dyn FnMut() -> Result<(), &'static str>,
) -> Result<Value, &'static str> {
    let check = || before_deadline(deadline, &|| canceled());
    check()?;
    before()?;
    let _apartment = Apartment::open()?;
    let _dpi = PhysicalDpi::open()?;
    let automation = bounded_automation()?;
    let mut rows = Vec::new();
    if let Some(bound) = binding
        && window_id.is_none_or(|id| id == bound.window_id)
        && let Ok(row) = candidate(&automation, bound)
    {
        rows.push(row);
    } else if binding.is_none() || window_id.is_none() {
        // An explicit id must not broaden to the desktop on a stale/invalid
        // handle. Only unscoped discovery enumerates visible top-level HWNDs.
        let windows = match window_id {
            Some(id) => parse_handle(id).into_iter().collect(),
            None => top_level()?,
        };
        for hwnd in windows {
            check()?;
            if let Ok(row) = identity(hwnd).and_then(|id| candidate(&automation, &id)) {
                rows.push(row);
            }
        }
    }
    check()?;
    Ok(json!({"candidates":rows, "truncated":false}))
}
