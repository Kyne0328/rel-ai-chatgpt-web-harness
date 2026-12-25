//! Captures only the held HWND. Protected or stale windows never retry via
//! another provider. Pixels and OCR intermediates stay in process memory.
use super::{Element, Geometry, OwnedTarget, STALE, TIMEOUT, UNAVAILABLE, before_deadline, clean,
    descendants, dimensions, geometry, geometry_on, window_pid};
use std::{ffi::c_void, ptr, thread, mem::size_of, time::{Duration, Instant, SystemTime, UNIX_EPOCH}};
use windows::{
    Foundation::{IClosable, Metadata::ApiInformation},
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        Imaging::{BitmapAlphaMode, BitmapEncoder, BitmapPixelFormat, SoftwareBitmap},
    },
    Media::Ocr::OcrEngine,
    Storage::Streams::{Buffer, DataReader, InMemoryRandomAccessStream},
    Win32::{
        Foundation::{HMODULE, LPARAM, RECT},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device},
            Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
            Dxgi::IDXGIDevice,
            Gdi::{BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS,
                DeleteDC, DeleteObject, EnumDisplayMonitors, GdiFlush, HDC, HGDIOBJ, HMONITOR,
                MONITOR_DEFAULTTONULL, MonitorFromRect, SelectObject},
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        System::{Performance::{QueryPerformanceCounter, QueryPerformanceFrequency}, WinRT::{
            Direct3D11::CreateDirect3D11DeviceFromDXGIDevice, Graphics::Capture::IGraphicsCaptureItemInterop,
            IBufferByteAccess,
        }},
        UI::WindowsAndMessaging::{GA_ROOT, GetAncestor, GetWindowDisplayAffinity, IsWindowVisible},
    },
    core::{BOOL, Error, HSTRING, Interface, factory},
};

const DENIED: &str = "COMPUTER_APP_CAPTURE_UNAVAILABLE";
const CAPTURE_FAILURE: &str = "WINDOWS_CAPTURE_FAILED";
const NO_PROVIDER: &str = "WINDOWS_COMPOSITOR_UNAVAILABLE";
const FRAME_TIMEOUT: &str = "WINDOWS_COMPOSITOR_TIMEOUT";
const MAX_PIXELS: usize = 16_777_216;
const MAX_PNG: usize = 4_194_304;

fn classify(error: Error) -> &'static str {
    match error.code().0 as u32 {
        0x80070005 | 0x800704ec => DENIED, // access denied or administrator policy
        0x80004001 | 0x80004002 | 0x80040154 | 0x887a0004 => NO_PROVIDER,
        _ => CAPTURE_FAILURE,
    }
}

fn wait<T>(
    status: impl Fn() -> windows::core::Result<i32>,
    results: impl FnOnce() -> windows::core::Result<T>,
    cancel: impl FnOnce() -> windows::core::Result<()>,
    deadline: Instant,
    canceled: &impl Fn() -> bool,
) -> Result<T, &'static str> {
    while status().map_err(classify)? == 0 {
        if let Err(error) = before_deadline(deadline, canceled) {
            let _ = cancel();
            return Err(error);
        }
        thread::sleep(Duration::from_millis(8));
    }
    before_deadline(deadline, canceled)?;
    results().map_err(classify)
}

macro_rules! finish {
    ($operation:expr, $deadline:expr, $canceled:expr) => {{
        let operation = $operation.map_err(classify)?;
        wait(|| operation.Status().map(|value| value.0), || operation.GetResults(),
            || operation.Cancel(), $deadline, $canceled)
    }};
}

struct Close<T: Interface>(T);
impl<T: Interface> Drop for Close<T> {
    fn drop(&mut self) {
        if let Ok(resource) = self.0.cast::<IClosable>() { let _ = resource.Close(); }
    }
}

fn same(a: RECT, b: RECT) -> bool {
    (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
}

fn bytes(width: i32, height: i32) -> Result<usize, &'static str> {
    if !(1..=8192).contains(&width) || !(1..=8192).contains(&height) { return Err(UNAVAILABLE); }
    let pixels = width as usize * height as usize;
    if pixels > MAX_PIXELS { return Err(UNAVAILABLE); }
    Ok(pixels * 4)
}

fn capture_bounds(target: &OwnedTarget<'_>, require_affinity: bool) -> Result<(RECT, bool), &'static str> {
    let bounds = target.visible_capture_bounds()?;
    // Even an exact HWND may host visible windows owned by another process.
    // A sibling process does not inherit approval by sharing a package name.
    for child in descendants(target.hwnd)? {
        // SAFETY: these are window handles from the bounded enumeration above.
        if !unsafe { IsWindowVisible(child) }.as_bool() { continue; }
        let pid = window_pid(child)?;
        if unsafe { GetAncestor(child, GA_ROOT) } != target.hwnd
            || (pid != target.expected.process.process_id
                && !target.expected.content.as_deref().is_some_and(|entry| entry.process.process_id == pid))
        { return Err(STALE); }
    }
    target.verify()?;
    let mut affinity = 0;
    // SAFETY: Win32 validates the already re-admitted HWND and writes one u32.
    // A non-layered classic window may not report affinity. Only WGC can
    // proceed in that case because its compositor owns capture protection;
    // PrintWindow always requires a positive WDA_NONE witness.
    let reported = match unsafe { GetWindowDisplayAffinity(target.hwnd, &mut affinity) } {
        Ok(()) if affinity == 0 => true,
        Ok(()) => return Err(DENIED),
        Err(error) => {
            if require_affinity || classify(error) == DENIED { return Err(DENIED); }
            false
        },
    };
    let (width, height) = dimensions(bounds).ok_or(UNAVAILABLE)?;
    bytes(width, height)?;
    Ok((bounds, reported))
}

fn dwm_bounds(target: &OwnedTarget<'_>) -> Result<RECT, &'static str> {
    let mut rect = RECT::default();
    // SAFETY: exact held owner HWND and writable rectangle for this DWM attribute.
    unsafe { DwmGetWindowAttribute(target.hwnd, DWMWA_EXTENDED_FRAME_BOUNDS,
        (&mut rect as *mut RECT).cast(), size_of::<RECT>() as u32) }.map_err(classify)?;
    let (width, height) = dimensions(rect).ok_or(STALE)?;
    bytes(width, height)?;
    Ok(rect)
}

/// Re-admit the exact window and the original coordinate space. Never
/// substitute a different source when mapping an observation back to input.
pub(super) fn verified_rect(target: &OwnedTarget<'_>, method: &str) -> Result<RECT, &'static str> {
    match method {
        "windows-graphics-capture" => {
            capture_bounds(target, false)?;
            dwm_bounds(target)
        }
        "win32-print-window" => Ok(capture_bounds(target, true)?.0),
        _ => Err(DENIED),
    }
}

fn qpc_100ns() -> Result<i64, &'static str> {
    let (mut counter, mut frequency) = (0i64, 0i64);
    // SAFETY: writable i64s; no clocks or process data are mutated.
    unsafe { QueryPerformanceCounter(&mut counter).and_then(|_| QueryPerformanceFrequency(&mut frequency)) }
        .map_err(|_| CAPTURE_FAILURE)?;
    if counter <= 0 || frequency <= 0 { return Err(CAPTURE_FAILURE); }
    i64::try_from(i128::from(counter) * 10_000_000 / i128::from(frequency)).map_err(|_| CAPTURE_FAILURE)
}

pub(super) struct Captured {
    bitmap: SoftwareBitmap,
    rect: RECT,
    method: &'static str,
    request_qpc: Option<i64>,
    frame_qpc: Option<i64>,
    fallback_reason: Option<&'static str>,
    captured_at_ms: u64,
}

impl Drop for Captured {
    fn drop(&mut self) { let _ = self.bitmap.Close(); }
}

pub(super) fn intersecting_monitors(rect: RECT) -> Result<Vec<HMONITOR>, &'static str> {
    unsafe extern "system" fn collect(monitor: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: the synchronous call below retains the vector for this callback.
        let monitors = unsafe { &mut *(data.0 as *mut Vec<HMONITOR>) };
        monitors.push(monitor);
        BOOL(i32::from(monitors.len() < 128))
    }
    let mut monitors = Vec::<HMONITOR>::with_capacity(128);
    // SAFETY: the rectangle restricts enumeration to intersecting monitors.
    if !unsafe { EnumDisplayMonitors(None, Some(&rect), Some(collect),
        LPARAM(&mut monitors as *mut Vec<HMONITOR> as isize)) }.as_bool() || monitors.len() >= 128
    { return Err(DENIED); }
    Ok(monitors)
}

// For split-screen windows, the explicitly selected display must intersect
// the window. Mapping is reliable for input only if the whole rect fits.
fn capture_geometry(rect: RECT, display: Option<&str>) -> Result<Geometry, &'static str> {
    let Some(display) = display else {
        // SAFETY: this asks for monitor geometry only, not a device context or pixels.
        let monitor = unsafe { MonitorFromRect(&rect, MONITOR_DEFAULTTONULL) };
        return geometry_on(rect, monitor).ok_or(DENIED);
    };
    let monitors = intersecting_monitors(rect)?;
    let mut matches = monitors.into_iter().filter_map(|m| geometry_on(rect, m)).filter(|g| g.display_id == display);
    let selected = matches.next().ok_or(DENIED)?;
    if matches.next().is_some() { return Err(DENIED); }
    Ok(selected)
}

pub(super) fn verify_provenance(
    target: &OwnedTarget<'_>, display: Option<&str>, provenance: &serde_json::Value,
) -> Result<(), &'static str> {
    let method = provenance["method"].as_str().ok_or(DENIED)?;
    let bounds = capture_geometry(verified_rect(target, method)?, display)?;
    if provenance["displayId"] != bounds.display_id || provenance["originX"] != bounds.x
        || provenance["originY"] != bounds.y || provenance["windowWidth"] != bounds.width
        || provenance["windowHeight"] != bounds.height
        || provenance["inputMappingReliable"] != bounds.fully_on_display
    { return Err(STALE); }
    Ok(())
}

impl Captured {
    pub(super) fn verify(&self, target: &OwnedTarget<'_>, display: Option<&str>) -> Result<Geometry, &'static str> {
        if !same(self.rect, verified_rect(target, self.method)?) { return Err(STALE); }
        capture_geometry(self.rect, display)
    }

    pub(super) fn provenance(&self, app: &str, target: &OwnedTarget<'_>) -> Result<serde_json::Value, &'static str> {
        self.provenance_on(app, target, None)
    }

    pub(super) fn provenance_on(&self, app: &str, target: &OwnedTarget<'_>, display: Option<&str>) -> Result<serde_json::Value, &'static str> {
        let bounds = self.verify(target, display)?;
        Ok(serde_json::json!({
            "scope":"app-window", "method": self.method, "app":app,
            "windowId": target.expected.window_id, "processId":target.expected.process.process_id,
            "processStartedAt":target.expected.process.process_started_at,
            "displayId": bounds.display_id, "capturedAt":self.captured_at_ms,
            "windowWidth":bounds.width, "windowHeight":bounds.height, "coordinateSpace":"window-local-pixels",
            "boundsSource": if self.frame_qpc.is_some() { "dwm-extended-frame" } else { "get-window-rect" },
            "originX":bounds.x, "originY":bounds.y,
            // The host may apply its current window/occlusion predicate to
            // this exact observation. Neither pixels nor a rectangle authorizes input.
            "inputMappingReliable":bounds.fully_on_display,
            "freshness": if self.frame_qpc.is_some() { "fresh-compositor-frame" } else { "owner-rendered-request" },
            "fallbackReason":self.fallback_reason, "frameQpc100ns":self.frame_qpc, "requestQpc100ns":self.request_qpc
        }))
    }

    pub(super) fn png(&self, deadline: Instant, canceled: &impl Fn() -> bool) -> Result<Vec<u8>, &'static str> {
        let stream = Close(InMemoryRandomAccessStream::new().map_err(classify)?);
        let encoder = finish!(BitmapEncoder::CreateAsync(BitmapEncoder::PngEncoderId().map_err(classify)?, &stream.0), deadline, canceled)?;
        encoder.SetSoftwareBitmap(&self.bitmap).map_err(classify)?;
        finish!(encoder.FlushAsync(), deadline, canceled)?;
        let size = stream.0.Size().map_err(classify)?;
        if size == 0 || size > MAX_PNG as u64 { return Err(UNAVAILABLE); }
        let input = stream.0.GetInputStreamAt(0).map_err(classify)?;
        let reader = Close(DataReader::CreateDataReader(&input).map_err(classify)?);
        let loaded = finish!(reader.0.LoadAsync(size as u32), deadline, canceled)?;
        if u64::from(loaded) != size { return Err(UNAVAILABLE); }
        let mut png = vec![0; size as usize];
        reader.0.ReadBytes(&mut png).map_err(classify)?;
        Ok(png)
    }
}

fn device() -> Result<IDirect3DDevice, &'static str> {
    let mut device: Option<ID3D11Device> = None;
    for kind in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        // SAFETY: default system adapter; flags select BGRA support, and the
        // optional device out pointer is live.
        match unsafe { D3D11CreateDevice(None, kind, HMODULE::default(), D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None, D3D11_SDK_VERSION, Some(&mut device), None, None) } {
            Ok(()) => break,
            Err(error) => {
                let category = classify(error);
                if category != NO_PROVIDER { return Err(category); }
            }
        }
    }
    let dxgi: IDXGIDevice = device.ok_or(NO_PROVIDER)?.cast().map_err(classify)?;
    // SAFETY: system D3D11-created DXGI device retained throughout conversion.
    unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }.map_err(classify)?.cast().map_err(classify)
}

fn now_ms() -> Result<u64, &'static str> {
    let epoch = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| UNAVAILABLE)?;
    u64::try_from(epoch.as_millis()).map_err(|_| UNAVAILABLE)
}

fn wgc(target: &OwnedTarget<'_>, deadline: Instant, canceled: &impl Fn() -> bool,
    recheck: &mut dyn FnMut() -> Result<(), &'static str>) -> Result<Captured, &'static str>
{
    let (before, affinity) = capture_bounds(target, false)?;
    let rect = dwm_bounds(target)?;
    if !GraphicsCaptureSession::IsSupported().map_err(classify)? { return Err(NO_PROVIDER); }
    let factory = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(classify)?;
    before_deadline(deadline, canceled)?;
    // SAFETY: the capture item is formed only from the held root HWND, never
    // a monitor, picker, supplied path or desktop duplication surface.
    let item: GraphicsCaptureItem = unsafe { factory.CreateForWindow(target.hwnd) }.map_err(classify)?;
    let size = item.Size().map_err(classify)?;
    bytes(size.Width, size.Height)?;
    let pool = Close(Direct3D11CaptureFramePool::CreateFreeThreaded(&device()?,
        DirectXPixelFormat::B8G8R8A8UIntNormalized, 2, size).map_err(classify)?);
    let session = Close(pool.0.CreateCaptureSession(&item).map_err(classify)?);
    let class = HSTRING::from("Windows.Graphics.Capture.GraphicsCaptureSession");
    if ApiInformation::IsPropertyPresent(&class, &HSTRING::from("IsCursorCaptureEnabled")).map_err(classify)? {
        session.0.SetIsCursorCaptureEnabled(false).map_err(classify)?;
    }
    if ApiInformation::IsPropertyPresent(&class, &HSTRING::from("IncludeSecondaryWindows")).map_err(classify)? {
        session.0.SetIncludeSecondaryWindows(false).map_err(classify)?;
    }
    recheck()?;
    before_deadline(deadline, canceled)?;
    let (present, current_affinity) = capture_bounds(target, false)?;
    if !same(before, present) || affinity != current_affinity || !same(rect, dwm_bounds(target)?) {
        return Err(STALE);
    }
    let request = qpc_100ns()?;
    let frame_deadline = (Instant::now() + Duration::from_millis(1500)).min(deadline);
    session.0.StartCapture().map_err(classify)?;
    let (frame, ticks) = loop {
        before_deadline(frame_deadline, canceled).map_err(|err| if err == TIMEOUT && Instant::now() < deadline { FRAME_TIMEOUT } else { err })?;
        match pool.0.TryGetNextFrame() {
            Ok(frame) => {
                let frame = Close(frame);
                let ticks = frame.0.SystemRelativeTime().map_err(classify)?.Duration;
                if ticks >= request { break (frame, ticks); }
            }
            // windows-core 0.62.2 projects the documented success-with-null
            // (no frame yet) to Error::empty(), whose exposed HRESULT is zero.
            Err(error) if error.code().0 == 0 => {},
            Err(error) => return Err(classify(error)),
        }
        thread::sleep(Duration::from_millis(8));
    };
    let content = frame.0.ContentSize().map_err(classify)?;
    if dimensions(rect) != Some((content.Width, content.Height)) || content.Width > size.Width || content.Height > size.Height {
        return Err(STALE);
    }
    let surface = frame.0.Surface().map_err(classify)?;
    let bitmap = finish!(SoftwareBitmap::CreateCopyFromSurfaceAsync(&surface), frame_deadline, canceled)?;
    let (after, post_affinity) = capture_bounds(target, false)?;
    // If a result would include any uninitialized surface padding, do not
    // disclose it; this version requires an exact content-sized surface.
    if bitmap.PixelWidth().map_err(classify)? != content.Width || bitmap.PixelHeight().map_err(classify)? != content.Height
        || !same(before, after) || affinity != post_affinity || !same(rect, dwm_bounds(target)?)
    { let _ = bitmap.Close(); return Err(STALE); }
    Ok(Captured { bitmap, rect, method:"windows-graphics-capture", request_qpc:Some(request), frame_qpc:Some(ticks), fallback_reason:None, captured_at_ms:now_ms()? })
}

struct Dc(HDC);
impl Drop for Dc {
    fn drop(&mut self) { let _ = unsafe { DeleteDC(self.0) }; }
}
struct Dib(HGDIOBJ);
impl Drop for Dib {
    fn drop(&mut self) { let _ = unsafe { DeleteObject(self.0) }; }
}
struct Selection<'a>(&'a Dc, HGDIOBJ);
impl Drop for Selection<'_> {
    fn drop(&mut self) { let _ = unsafe { SelectObject(self.0.0, self.1) }; }
}
fn print_window(target: &OwnedTarget<'_>, reason: &'static str, deadline: Instant, canceled: &impl Fn() -> bool,
    recheck: &mut dyn FnMut() -> Result<(), &'static str>) -> Result<Captured, &'static str>
{
    let (rect, _) = capture_bounds(target, true)?;
    let (width, height) = dimensions(rect).ok_or(UNAVAILABLE)?;
    let length = bytes(width, height)?;
    let raw_dc = unsafe { CreateCompatibleDC(None) };
    if raw_dc.0.is_null() { return Err(UNAVAILABLE); }
    let dc = Dc(raw_dc);
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER { biSize:size_of::<BITMAPINFOHEADER>() as u32,
        biWidth:width, biHeight:-height, biPlanes:1, biBitCount:32, biCompression: BI_RGB.0, ..Default::default() };
    let mut bits: *mut c_void = ptr::null_mut();
    // SAFETY: fixed 32-bit top-down overflow-checked bitmap; no shared section
    // or screen DC is used. bits stays live with the returned object.
    let handle = unsafe { CreateDIBSection(Some(dc.0), &info, DIB_RGB_COLORS, &mut bits, None, 0) }
        .map_err(classify)?;
    let dib = Dib(HGDIOBJ(handle.0));
    if bits.is_null() { return Err(UNAVAILABLE); }
    // SAFETY: initialize every byte, including pixels the owner may not paint.
    unsafe { ptr::write_bytes(bits.cast::<u8>(), 0, length) };
    let previous = unsafe { SelectObject(dc.0, dib.0) };
    if previous.0.is_null() || previous.0 as isize == -1 { return Err(UNAVAILABLE); }
    let _selected = Selection(&dc, previous);
    recheck()?;
    before_deadline(deadline, canceled)?;
    if !same(rect, capture_bounds(target, true)?.0) { return Err(STALE); }
    // SAFETY: only the re-admitted window is asked to render; no BitBlt,
    // Desktop Duplication or neighboring window ever enters this fallback.
    if !unsafe { PrintWindow(target.hwnd, dc.0, PRINT_WINDOW_FLAGS(0)).as_bool() && GdiFlush().as_bool() } {
        return Err(DENIED);
    }
    before_deadline(deadline, canceled)?;
    if !same(rect, capture_bounds(target, true)?.0) { return Err(STALE); }
    let buffer = Buffer::Create(length as u32).map_err(classify)?;
    buffer.SetLength(length as u32).map_err(classify)?;
    let pointer = unsafe { buffer.cast::<IBufferByteAccess>().map_err(classify)?.Buffer() }.map_err(classify)?;
    if pointer.is_null() { return Err(UNAVAILABLE); }
    // SAFETY: live disjoint DIB and WinRT Buffer of the same verified size.
    unsafe { ptr::copy_nonoverlapping(bits.cast::<u8>(), pointer, length); }
    let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buffer, BitmapPixelFormat::Bgra8,
        width, height, BitmapAlphaMode::Ignore).map_err(classify)?;
    Ok(Captured { bitmap, rect, method:"win32-print-window", request_qpc:None, frame_qpc:None, fallback_reason:Some(reason), captured_at_ms:now_ms()? })
}

/// A wait cannot mistake a change in renderer for a changed application.
/// Only the initial, uncommitted compositor probe may select the existing
/// owner-rendered compatibility path. No policy or stale error can do that.
#[derive(Default)]
pub(super) enum Series {
    #[default]
    Unselected,
    Compositor,
    Owner(&'static str),
}

impl Series {
    pub(super) fn sample(&mut self, target: &OwnedTarget<'_>, deadline: Instant, canceled: &impl Fn() -> bool,
        recheck: &mut dyn FnMut() -> Result<(), &'static str>) -> Result<Captured, &'static str>
    {
        before_deadline(deadline, canceled)?;
        match *self {
            Self::Owner(reason) => return print_window(target, reason, deadline, canceled, recheck),
            Self::Compositor => return wgc(target, deadline, canceled, recheck),
            Self::Unselected => {}
        }
        let reason = match wgc(target, deadline, canceled, recheck) {
            Ok(frame) => { *self = Self::Compositor; return Ok(frame); }
            Err(NO_PROVIDER) => "compositor-unavailable",
            Err(FRAME_TIMEOUT) => "compositor-frame-timeout",
            Err(error) => return Err(error),
        };
        before_deadline(deadline, canceled)?;
        recheck()?;
        let frame = print_window(target, reason, deadline, canceled, recheck)?;
        *self = Self::Owner(reason);
        Ok(frame)
    }
}

pub(super) fn ocr_available() -> bool { OcrEngine::TryCreateFromUserProfileLanguages().is_ok() }

pub(super) fn ocr(pixels: &Captured, max: usize, deadline: Instant, canceled: &impl Fn() -> bool)
    -> Result<Vec<Element>, &'static str>
{
    let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(classify)?;
    let (width, height) = dimensions(pixels.rect).ok_or(UNAVAILABLE)?;
    let max_dim = OcrEngine::MaxImageDimension().map_err(classify)?;
    if width as u32 > max_dim || height as u32 > max_dim { return Err(UNAVAILABLE); }
    let converted = Close(SoftwareBitmap::ConvertWithAlpha(&pixels.bitmap, BitmapPixelFormat::Bgra8,
        BitmapAlphaMode::Ignore).map_err(classify)?);
    let result = finish!(engine.RecognizeAsync(&converted.0), deadline, canceled)?;
    let lines = result.Lines().map_err(classify)?;
    let mut rows = Vec::new();
    for i in 0..lines.Size().map_err(classify)?.min((max * 8) as u32) {
        before_deadline(deadline, canceled)?;
        if rows.len() >= max { break; }
        let line = lines.GetAt(i).map_err(classify)?;
        let name = clean(line.Text().map_err(classify)?.to_string(), 500);
        if name.is_empty() { continue; }
        let words = line.Words().map_err(classify)?;
        let count = words.Size().map_err(classify)?;
        if count == 0 || count > 512 { continue; }
        let (mut left, mut top, mut right, mut bottom) = (f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for index in 0..count {
            before_deadline(deadline, canceled)?;
            let rect = words.GetAt(index).map_err(classify)?.BoundingRect().map_err(classify)?;
            left = left.min(rect.X); top = top.min(rect.Y);
            right = right.max(rect.X + rect.Width); bottom = bottom.max(rect.Y + rect.Height);
        }
        if ![left, top, right, bottom].iter().all(|value| value.is_finite())
            || left < 0.0 || top < 0.0 || right > width as f32 || bottom > height as f32 || right <= left || bottom <= top
        { continue; }
        let rect = RECT { left: pixels.rect.left.checked_add(left.floor() as i32).ok_or(UNAVAILABLE)?,
            top: pixels.rect.top.checked_add(top.floor() as i32).ok_or(UNAVAILABLE)?,
            right: pixels.rect.left.checked_add(right.ceil() as i32).ok_or(UNAVAILABLE)?,
            bottom: pixels.rect.top.checked_add(bottom.ceil() as i32).ok_or(UNAVAILABLE)? };
        let Some(geometry) = geometry(rect) else { continue };
        rows.push(Element { target_id:String::new(), source:"ocr", role:"Text", name, automation_id:String::new(),
            class_name:"Windows.Media.Ocr".to_owned(), enabled:true, geometry, patterns:Vec::new() });
    }
    Ok(rows)
}
