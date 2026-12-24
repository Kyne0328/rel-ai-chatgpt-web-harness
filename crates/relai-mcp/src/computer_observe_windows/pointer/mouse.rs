//! Display-local points may enter only through the existing authorized app
//! turn. The host retains observation IDs; public fields cannot supply a
//! window handle, process identity, capture, lease or permission.
use super::UNVERIFIED;
use serde_json::Value;

const INVALID: &str = "INVALID_TOOL_ARGUMENTS";

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
struct Point {
    x: i32,
    y: i32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Gesture {
    Move,
    Click,
    Double,
    Right,
    Drag(Point),
    Wheel {
        direction: &'static str,
        distance: i32,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    start: Option<Point>,
    gesture: Gesture,
}

fn submissions(gesture: Gesture) -> i32 {
    match gesture {
        Gesture::Double => 2,
        Gesture::Wheel { distance, .. } => ((distance + 99) / 100).min(200),
        _ => 1,
    }
}

fn integer(value: &Value, min: i32) -> Result<i32, &'static str> {
    let number = value
        .as_f64()
        .or_else(|| value.as_str()?.trim().parse().ok())
        .filter(|v| v.is_finite())
        .ok_or(INVALID)?;
    // Math.round, including ties toward +infinity for negative fractions.
    let rounded = number.floor()
        + if number - number.floor() >= 0.5 {
            1.0
        } else {
            0.0
        };
    if !(f64::from(min)..=100_000.0).contains(&rounded) {
        return Err(INVALID);
    }
    Ok(rounded as i32)
}

fn stored(row: &Value, key: &str) -> Result<i32, &'static str> {
    row[key]
        .as_i64()
        .and_then(|n| n.try_into().ok())
        .ok_or(UNVERIFIED)
}

fn remap(local: i32, image: i32, source: i32, origin: i32) -> Result<i32, &'static str> {
    if !(0..image).contains(&local) || source <= 0 || origin < 0 {
        return Err(UNVERIFIED);
    }
    let offset = i64::from(local) * i64::from(source) / i64::from(image);
    origin.checked_add(offset as i32).ok_or(UNVERIFIED)
}

fn plan(action: &str, args: &Value, observation: Option<&Value>) -> Result<Plan, &'static str> {
    let point = |x: &str, y: &str| -> Result<Point, &'static str> {
        let x = integer(&args[x], 0)?;
        let y = integer(&args[y], 0)?;
        let Some(row) = observation else {
            return Ok(Point { x, y });
        };
        Ok(Point {
            x: remap(
                x,
                stored(row, "imageWidth")?,
                stored(row, "sourceWidth")?,
                stored(row, "originX")?,
            )?,
            y: remap(
                y,
                stored(row, "imageHeight")?,
                stored(row, "sourceHeight")?,
                stored(row, "originY")?,
            )?,
        })
    };
    let start = if action == "scroll" && args.get("x").is_none() && args.get("y").is_none() {
        if observation.is_some() {
            return Err(UNVERIFIED);
        }
        None
    } else {
        Some(point("x", "y")?)
    };
    let gesture = match action {
        "move" => Gesture::Move,
        "click" => Gesture::Click,
        "double_click" => Gesture::Double,
        "right_click" => Gesture::Right,
        "drag" => Gesture::Drag(point("toX", "toY")?),
        "scroll" => {
            let raw = args["direction"].as_str().ok_or(INVALID)?;
            let direction = ["up", "down", "left", "right"]
                .into_iter()
                .find(|s| s.eq_ignore_ascii_case(raw))
                .ok_or(INVALID)?;
            let distance = if args["distance"].is_null() || args["distance"] == "" {
                700
            } else {
                integer(&args["distance"], 1)?
            };
            Gesture::Wheel {
                direction,
                distance,
            }
        }
        _ => return Err(INVALID),
    };
    Ok(Plan { start, gesture })
}

fn fresh(stamp: &Value, now_ms: u64) -> Result<(), &'static str> {
    match stamp.as_u64().and_then(|start| now_ms.checked_sub(start)) {
        Some(0..=30_000) => Ok(()),
        _ => Err(UNVERIFIED),
    }
}

fn proof<'a>(
    app: &str,
    display: Option<&str>,
    observation_id: Option<&str>,
    observation: Option<&'a Value>,
    now_ms: u64,
) -> Result<Option<&'a Value>, &'static str> {
    let Some(record) = observation else {
        return if observation_id.is_none() {
            Ok(None)
        } else {
            Err(UNVERIFIED)
        };
    };
    let capture = &record["capture"];
    if observation_id.is_none()
        || observation_id != record["id"].as_str()
        || record["app"] != app
        || record["displayId"] != capture["displayId"]
        || display.is_some_and(|id| capture["displayId"] != id)
        || record["originX"] != capture["originX"]
        || record["originY"] != capture["originY"]
        || record["sourceWidth"] != capture["windowWidth"]
        || record["sourceHeight"] != capture["windowHeight"]
    {
        return Err(UNVERIFIED);
    }
    fresh(&record["capturedAt"], now_ms)?;
    fresh(&capture["capturedAt"], now_ms)?;
    Ok(Some(capture))
}

// Disambiguate only fresh OCR rows of the same display and exact normalized
// text. Neither a nearby unrelated label nor an ordinal can authorize input.
pub(super) fn current_ocr(original: &Value, rows: &[Value]) -> Result<(i32, i32), &'static str> {
    let name = original["name"]
        .as_str()
        .ok_or(UNVERIFIED)?
        .trim()
        .to_lowercase();
    let display = original["displayId"].as_str().ok_or(UNVERIFIED)?;
    let width = stored(original, "width")?;
    let height = stored(original, "height")?;
    if name.is_empty() || display.is_empty() || width <= 0 || height <= 0 {
        return Err(UNVERIFIED);
    }
    let (x, y) = (stored(original, "centerX")?, stored(original, "centerY")?);
    let mut ranked = Vec::new();
    for row in rows {
        if row["source"] != "ocr"
            || row["displayId"] != display
            || !row["name"]
                .as_str()
                .is_some_and(|n| n.trim().to_lowercase() == name)
        {
            continue;
        }
        let point = Point {
            x: stored(row, "centerX")?,
            y: stored(row, "centerY")?,
        };
        let d = (f64::from(point.x) - f64::from(x)).hypot(f64::from(point.y) - f64::from(y));
        ranked.push((d, point, &row["enabled"]));
    }
    ranked.sort_by(|a, b| a.0.total_cmp(&b.0));
    let &(distance, point, enabled) = ranked.first().ok_or(UNVERIFIED)?;
    if enabled != true
        || distance > (2.0 * f64::from(width).hypot(f64::from(height))).max(80.0)
        || ranked
            .get(1)
            .is_some_and(|runner| runner.0 - distance < 24.0)
    {
        return Err(UNVERIFIED);
    }
    Ok((point.x, point.y))
}

// Preflight each point to be submitted, not just the drag endpoints. The
// entire press/move/release sequence must fit one bounded SendInput array.
fn drag_path(from: Point, to: Point) -> Vec<Point> {
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let count = ((dx.abs().max(dy.abs()) + 7) / 8).clamp(1, 128);
    (1..=count)
        .map(|step| Point {
            x: (i64::from(from.x) + dx * step / count) as i32,
            y: (i64::from(from.y) + dy * step / count) as i32,
        })
        .collect()
}

// Require the selected absolute value to round-trip to the same physical
// pixel under both endpoint and 16-bit cell interpretations.
fn normalized(value: i32, origin: i32, extent: i32) -> Result<i32, &'static str> {
    let pixel = i64::from(value) - i64::from(origin);
    let extent = i64::from(extent);
    if !(2..=65_536).contains(&extent) || !(0..extent).contains(&pixel) {
        return Err(UNVERIFIED);
    }
    let first = (pixel * 65_536 + extent - 1) / extent;
    let last = ((pixel + 1) * 65_536 - 1) / extent;
    let candidate = ((pixel * 65_535 + (extent - 1) / 2) / (extent - 1)).clamp(first, last);
    if (candidate * (extent - 1) + 32_767) / 65_535 != pixel {
        return Err(UNVERIFIED);
    }
    Ok(candidate as i32)
}

#[cfg(windows)]
pub(crate) use native::{center, execute};

#[cfg(windows)]
mod native {
    use super::super::super::{
        GA_ROOT, GetAncestor, OwnedTarget, POINT, PhysicalDpi, RECT, WindowIdentity,
        before_deadline, capture, geometry, window_pid,
    };
    use super::super::{Check, UNKNOWN};
    use super::*;
    use serde_json::json;
    use std::{
        mem::size_of,
        time::{Duration, Instant, SystemTime, UNIX_EPOCH},
    };
    use windows::Win32::UI::{
        Input::KeyboardAndMouse::{
            GetAsyncKeyState, INPUT, INPUT_0, INPUT_MOUSE, MOUSE_EVENT_FLAGS, MOUSEEVENTF_ABSOLUTE,
            MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE,
            MOUSEEVENTF_MOVE_NOCOALESCE, MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP,
            MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL, MOUSEINPUT, SendInput, VK_CONTROL,
            VK_LBUTTON, VK_LWIN, VK_MBUTTON, VK_MENU, VK_RBUTTON, VK_RWIN, VK_SHIFT, VK_XBUTTON1,
            VK_XBUTTON2,
        },
        WindowsAndMessaging::{
            GUITHREADINFO, GetClipCursor, GetForegroundWindow, GetGUIThreadInfo,
            GetPhysicalCursorPos, GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
            SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SetPhysicalCursorPos, WindowFromPoint,
        },
    };

    fn now() -> Result<u64, &'static str> {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| UNVERIFIED)?
            .as_millis()
            .try_into()
            .map_err(|_| UNVERIFIED)
    }

    struct Frame<'a> {
        capture: Option<&'a Value>,
        rect: RECT,
        display: String,
        origin: Point,
        center: Point,
    }

    impl<'a> Frame<'a> {
        fn admit(
            app: &str,
            target: &OwnedTarget<'_>,
            display: Option<&str>,
            capture: Option<&'a Value>,
        ) -> Result<Self, &'static str> {
            let rect = if let Some(proof) = capture {
                let expected = target.expected;
                fresh(&proof["capturedAt"], now()?)?;
                if proof["scope"] != "app-window"
                    || proof["app"] != app
                    || proof["windowId"] != expected.window_id
                    || proof["processId"] != expected.process.process_id
                    || proof["processStartedAt"] != expected.process.process_started_at
                    || proof["coordinateSpace"] != "window-local-pixels"
                    || proof["inputMappingReliable"] != true
                {
                    return Err(UNVERIFIED);
                }
                let method = proof["method"].as_str().ok_or(UNVERIFIED)?;
                match method {
                    "windows-graphics-capture" => {
                        let request = proof["requestQpc100ns"].as_i64().ok_or(UNVERIFIED)?;
                        let frame = proof["frameQpc100ns"].as_i64().ok_or(UNVERIFIED)?;
                        if request <= 0
                            || frame < request
                            || proof["boundsSource"] != "dwm-extended-frame"
                            || proof["freshness"] != "fresh-compositor-frame"
                        {
                            return Err(UNVERIFIED);
                        }
                    }
                    "win32-print-window"
                        if proof["boundsSource"] == "get-window-rect"
                            && proof["freshness"] == "owner-rendered-request" => {}
                    _ => return Err(UNVERIFIED),
                }
                capture::verified_rect(target, method)?
            } else {
                target.visible_capture_bounds()?
            };
            let bounds = geometry(rect).ok_or(UNVERIFIED)?;
            if !bounds.fully_on_display || display.is_some_and(|id| bounds.display_id != id) {
                return Err(UNVERIFIED);
            }
            let origin = Point {
                x: rect.left.checked_sub(bounds.x).ok_or(UNVERIFIED)?,
                y: rect.top.checked_sub(bounds.y).ok_or(UNVERIFIED)?,
            };
            if let Some(proof) = capture {
                if proof["displayId"] != bounds.display_id
                    || proof["originX"] != bounds.x
                    || proof["originY"] != bounds.y
                    || proof["windowWidth"] != bounds.width
                    || proof["windowHeight"] != bounds.height
                {
                    return Err(UNVERIFIED);
                }
            } else if display.is_none() && (origin.x != 0 || origin.y != 0) {
                // Unqualified direct coordinates belong to the primary monitor.
                return Err(UNVERIFIED);
            }
            Ok(Self {
                capture,
                rect,
                display: bounds.display_id,
                origin,
                center: Point {
                    x: bounds.center_x,
                    y: bounds.center_y,
                },
            })
        }

        fn physical(&self, point: Point) -> Result<POINT, &'static str> {
            let x = self.origin.x.checked_add(point.x).ok_or(UNVERIFIED)?;
            let y = self.origin.y.checked_add(point.y).ok_or(UNVERIFIED)?;
            if !(self.rect.left..self.rect.right).contains(&x)
                || !(self.rect.top..self.rect.bottom).contains(&y)
            {
                return Err(UNVERIFIED);
            }
            Ok(POINT { x, y })
        }
    }

    #[derive(Clone, Copy, PartialEq)]
    struct VirtualDesktop(i32, i32, i32, i32);
    fn desktop() -> VirtualDesktop {
        // SAFETY: geometry only, under per-monitor-v2 awareness.
        unsafe {
            VirtualDesktop(
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        }
    }

    fn event(flags: MOUSE_EVENT_FLAGS, delta: i32, dx: i32, dy: i32) -> INPUT {
        INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: delta as u32,
                    dwFlags: flags,
                    ..Default::default()
                },
            },
        }
    }

    fn events(
        gesture: Gesture,
        path: &[POINT],
        area: VirtualDesktop,
    ) -> Result<Vec<INPUT>, &'static str> {
        let down = event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0);
        let up = event(MOUSEEVENTF_LEFTUP, 0, 0, 0);
        match gesture {
            Gesture::Move => Ok(Vec::new()),
            Gesture::Click | Gesture::Double => Ok(vec![down, up]),
            Gesture::Right => Ok(vec![
                event(MOUSEEVENTF_RIGHTDOWN, 0, 0, 0),
                event(MOUSEEVENTF_RIGHTUP, 0, 0, 0),
            ]),
            Gesture::Wheel { direction, .. } => {
                let flag = if matches!(direction, "left" | "right") {
                    MOUSEEVENTF_HWHEEL
                } else {
                    MOUSEEVENTF_WHEEL
                };
                let delta = if matches!(direction, "up" | "right") {
                    120
                } else {
                    -120
                };
                Ok(vec![event(flag, delta, 0, 0)])
            }
            Gesture::Drag(_) => {
                let mut result = vec![down];
                for p in path {
                    result.push(event(
                        MOUSEEVENTF_MOVE
                            | MOUSEEVENTF_VIRTUALDESK
                            | MOUSEEVENTF_ABSOLUTE
                            | MOUSEEVENTF_MOVE_NOCOALESCE,
                        0,
                        normalized(p.x, area.0, area.2)?,
                        normalized(p.y, area.1, area.3)?,
                    ));
                }
                result.push(up);
                Ok(result)
            }
        }
    }

    // Input is global in Win32; never describe this as delivery to an HWND.
    // Re-hit-test before each submission (including after the cursor moves).
    // Verify capture, monitor and target geometry before checking the hit.
    #[allow(clippy::too_many_arguments)]
    fn deliver(
        app: &str,
        target: &OwnedTarget<'_>,
        frame: Frame<'_>,
        plan: Plan,
        deadline: Instant,
        canceled: &impl Fn() -> bool,
        before_effect: Check<'_>,
        recheck: Check<'_>,
        mut semantic: impl FnMut() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let point = plan.start.unwrap_or(frame.center);
        let start = frame.physical(point)?;
        let path = match plan.gesture {
            Gesture::Drag(to) => drag_path(point, to)
                .into_iter()
                .map(|p| frame.physical(p))
                .collect::<Result<Vec<_>, _>>()?,
            _ => Vec::new(),
        };
        let area = desktop();
        let packets = events(plan.gesture, &path, area)?;
        let mut guard = |at_cursor: bool| {
            recheck()?;
            before_deadline(deadline, canceled)?;
            semantic()?;
            let fresh = Frame::admit(app, target, Some(&frame.display), frame.capture)?;
            if frame.rect != fresh.rect || frame.origin != fresh.origin || desktop() != area {
                return Err(UNVERIFIED);
            }
            let mut gui = GUITHREADINFO {
                cbSize: size_of::<GUITHREADINFO>() as u32,
                ..Default::default()
            };
            let mut clip = RECT::default();
            // SAFETY: these calls neither redirect input nor change focus. An
            // active menu/capture/held key can divert an otherwise valid hit.
            unsafe {
                GetGUIThreadInfo(0, &mut gui).map_err(|_| UNVERIFIED)?;
                if !gui.hwndCapture.0.is_null()
                    || !gui.hwndMenuOwner.0.is_null()
                    || !gui.hwndMoveSize.0.is_null()
                    || (matches!(plan.gesture, Gesture::Wheel { .. })
                        && GetForegroundWindow() != target.hwnd)
                    || [
                        VK_LBUTTON,
                        VK_RBUTTON,
                        VK_MBUTTON,
                        VK_XBUTTON1,
                        VK_XBUTTON2,
                        VK_CONTROL,
                        VK_MENU,
                        VK_SHIFT,
                        VK_LWIN,
                        VK_RWIN,
                    ]
                    .iter()
                    .any(|key| GetAsyncKeyState(i32::from(key.0)) < 0)
                {
                    return Err(UNVERIFIED);
                }
                GetClipCursor(&mut clip).map_err(|_| UNVERIFIED)?;
                for &p in path.iter().chain(std::iter::once(&start)) {
                    if !(clip.left..clip.right).contains(&p.x)
                        || !(clip.top..clip.bottom).contains(&p.y)
                    {
                        return Err(UNVERIFIED);
                    }
                    let hit = WindowFromPoint(p);
                    let pid = window_pid(hit)?;
                    if GetAncestor(hit, GA_ROOT) != target.hwnd
                        || (pid != target.expected.process.process_id
                            && !target
                                .expected
                                .content
                                .as_deref()
                                .is_some_and(|child| child.process.process_id == pid))
                    {
                        return Err(UNVERIFIED);
                    }
                }
                if at_cursor {
                    let mut position = POINT::default();
                    GetPhysicalCursorPos(&mut position).map_err(|_| UNVERIFIED)?;
                    if position != start {
                        return Err(UNVERIFIED);
                    }
                }
            }
            if window_pid(target.hwnd)? != target.expected.process.process_id {
                return Err(UNVERIFIED);
            }
            before_deadline(deadline, canceled)
        };
        guard(false)?;
        before_effect()?;
        guard(false).map_err(|_| UNKNOWN)?;
        // SAFETY: exact display-local conversion and its current root hit were
        // checked above. Never use a relative move or a second app as fallback.
        unsafe { SetPhysicalCursorPos(start.x, start.y) }.map_err(|_| UNKNOWN)?;
        for index in 0..submissions(plan.gesture) {
            if index != 0 && matches!(plan.gesture, Gesture::Wheel { .. }) {
                std::thread::sleep(Duration::from_millis(30));
            }
            guard(true).map_err(|_| UNKNOWN)?;
            if !packets.is_empty() {
                // SAFETY: one owned, bounded INPUT_MOUSE array, never split
                // button-down and button-up across calls. A partial count is
                // uncertain: don't send a compensating click or retry.
                if unsafe { SendInput(&packets, size_of::<INPUT>() as i32) } != packets.len() as u32
                {
                    return Err(UNKNOWN);
                }
            }
        }

        recheck()
            .and_then(|_| before_deadline(deadline, canceled))
            .map_err(|_| UNKNOWN)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn center(
        app: &str,
        target: &OwnedTarget<'_>,
        proof: &Value,
        display: &str,
        x: i32,
        y: i32,
        deadline: Instant,
        canceled: &impl Fn() -> bool,
        before_effect: Check<'_>,
        recheck: Check<'_>,
        semantic: impl FnMut() -> Result<(), &'static str>,
    ) -> Result<(), &'static str> {
        let frame = Frame::admit(app, target, Some(display), Some(proof))?;
        let plan = Plan {
            start: Some(Point { x, y }),
            gesture: Gesture::Click,
        };
        deliver(
            app,
            target,
            frame,
            plan,
            deadline,
            canceled,
            before_effect,
            recheck,
            semantic,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn execute(
        app: &str,
        identity: &WindowIdentity,
        action: &str,
        args: &Value,
        observation: Option<&Value>,
        deadline: Instant,
        canceled: &impl Fn() -> bool,
        before_effect: Check<'_>,
        recheck: Check<'_>,
    ) -> Result<Value, &'static str> {
        if app.trim().is_empty()
            || app.encode_utf16().count() > 240
            || app.chars().any(char::is_control)
            || !args.is_object()
        {
            return Err(INVALID);
        }
        let text = |field: &str| -> Result<Option<&str>, &'static str> {
            match args.get(field) {
                None | Some(Value::Null) => Ok(None),
                Some(Value::String(s)) => Ok(Some(s.trim()).filter(|s| !s.is_empty())),
                _ => Err(INVALID),
            }
        };
        let display = text("displayId")?;
        let capture = proof(app, display, text("observationId")?, observation, now()?)?;
        let plan = plan(action, args, observation)?;
        let deadline = deadline.min(Instant::now() + Duration::from_secs(8));
        recheck()?;
        before_deadline(deadline, canceled)?;
        let _dpi = PhysicalDpi::open()?;
        let target = OwnedTarget::open(identity)?;
        let frame = Frame::admit(app, &target, display, capture)?;
        let mut result = json!({"executed":true});
        if capture.is_some() || display.is_some() {
            result["displayId"] = json!(frame.display);
        }
        if let Some(start) = plan.start {
            result["x"] = json!(start.x);
            result["y"] = json!(start.y);
        }
        match plan.gesture {
            Gesture::Drag(to) => {
                result["toX"] = json!(to.x);
                result["toY"] = json!(to.y);
            }
            Gesture::Wheel {
                direction,
                distance,
            } => {
                result["direction"] = json!(direction);
                result["distance"] = json!(distance);
            }
            _ => {}
        }
        deliver(
            app,
            &target,
            frame,
            plan,
            deadline,
            canceled,
            before_effect,
            recheck,
            || Ok(()),
        )?;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn observation() -> Value {
        json!({"id":"obs1","app":"fixture","displayId":"d1","capturedAt":1500,
            "originX":50,"originY":70,"imageWidth":100,"imageHeight":50,
            "sourceWidth":200,"sourceHeight":150,
            "capture":{"windowWidth":200,"windowHeight":150,"originX":50,"originY":70,
                "displayId":"d1","capturedAt":1000}})
    }

    #[test]
    fn no_downgrade_to_raw_coordinates_or_stale_pixels() {
        let record = observation();
        let retained = Some(&record);
        assert_eq!(
            proof("fixture", None, Some("obs1"), retained, 31_000),
            Ok(Some(&record["capture"]))
        );
        assert_eq!(proof("fixture", None, None, None, 31_000), Ok(None));
        for (app, display, id, row, now_ms) in [
            ("fixture", None, Some("obs1"), None, 2000),
            ("fixture", None, None, retained, 2000),
            ("fixture", None, Some("obs2"), retained, 2000),
            ("fixture", Some("d2"), Some("obs1"), retained, 2000),
            ("another", None, Some("obs1"), retained, 2000),
            ("fixture", None, Some("obs1"), retained, 31_001),
            ("fixture", None, Some("obs1"), retained, 1499),
        ] {
            assert_eq!(proof(app, display, id, row, now_ms), Err(UNVERIFIED));
        }
        for field in [
            "originX",
            "originY",
            "sourceWidth",
            "sourceHeight",
            "displayId",
        ] {
            let mut changed = record.clone();
            changed[field] = json!(0);
            assert_eq!(
                proof("fixture", None, Some("obs1"), Some(&changed), 2000),
                Err(UNVERIFIED)
            );
        }
    }

    #[test]
    fn image_points_round_once_and_both_drag_endpoints_map_to_source() {
        let record = observation();
        let args = json!({"x":0,"y":0.5,"toX":99,"toY":49});
        assert_eq!(
            plan("drag", &args, Some(&record)).unwrap(),
            Plan {
                start: Some(Point { x: 50, y: 73 }),
                gesture: Gesture::Drag(Point { x: 248, y: 217 })
            }
        );
        assert_eq!(
            plan("click", &args, None).unwrap().start,
            Some(Point { x: 0, y: 1 })
        );
        assert!(
            plan(
                "drag",
                &json!({"x":0,"y":0,"toX":100,"toY":1}),
                Some(&record)
            )
            .is_err()
        );
        assert!(plan("click", &json!({"x":-1,"y":0}), None).is_err());
        assert!(plan("scroll", &json!({"direction":"up"}), Some(&record)).is_err());
        assert!(plan("scroll", &json!({"direction":"up","x":1}), None).is_err());
        assert!(plan("scroll", &json!({"direction":"sideways"}), None).is_err());
        assert!(plan("activate", &args, None).is_err());
        assert!(remap(1, 2, i32::MAX, i32::MAX).is_err());
        assert!(remap(0, 0, 2, 2).is_err());
    }

    #[test]
    fn wheel_direction_bounds_and_counts_match_windows_contract() {
        for direction in ["UP", "down", "left", "right"] {
            let normal = plan("scroll", &json!({"direction":direction}), None).unwrap();
            assert_eq!(normal.start, None);
            assert_eq!(submissions(normal.gesture), 7);
            for (distance, count) in [(1, 1), (100, 1), (101, 2), (100_000, 200)] {
                let row = plan(
                    "scroll",
                    &json!({"direction":direction,"distance":distance}),
                    None,
                )
                .unwrap();
                assert_eq!(submissions(row.gesture), count);
            }
            for distance in [-1, 0, 100_001] {
                assert!(
                    plan(
                        "scroll",
                        &json!({"direction":direction,"distance":distance}),
                        None
                    )
                    .is_err()
                );
            }
        }
        assert_eq!(submissions(Gesture::Double), 2);
        assert_eq!(submissions(Gesture::Click), 1);
        assert_eq!(submissions(Gesture::Right), 1);
    }

    #[test]
    fn stale_ambiguous_or_foreign_ocr_never_selects_a_center() {
        let row = |x| {
            json!({"name":"Test","displayId":"monitor","source":"ocr",
            "centerX":x,"centerY":10,"width":8,"height":4,"enabled":true})
        };
        let initial = row(10);
        assert_eq!(current_ocr(&initial, &[row(35), row(11)]), Ok((11, 10)));
        assert_eq!(current_ocr(&initial, &[row(34), row(11)]), Err(UNVERIFIED));
        assert_eq!(current_ocr(&initial, &[row(90)]), Ok((90, 10)));
        assert_eq!(current_ocr(&initial, &[row(91)]), Err(UNVERIFIED));
        for (field, value) in [
            ("name", json!("Other")),
            ("source", json!("uia")),
            ("displayId", json!("other")),
            ("enabled", json!(false)),
        ] {
            let mut candidate = row(10);
            candidate[field] = value;
            assert_eq!(current_ocr(&initial, &[candidate]), Err(UNVERIFIED));
        }
    }

    #[test]
    fn virtual_desktop_mapping_and_drag_submissions_stay_in_bounds() {
        for width in [640, 1280, 1920, 3440, 7680, 16384] {
            for x in 0..width {
                let norm = i64::from(normalized(x - 1920, -1920, width).unwrap());
                assert_eq!(norm * i64::from(width) / 65536, i64::from(x));
                assert_eq!((norm * i64::from(width - 1) + 32767) / 65535, i64::from(x));
            }
        }
        assert!(normalized(-1921, -1920, 3840).is_err());
        assert!(normalized(1920, -1920, 3840).is_err());
        assert!(normalized(0, 0, 65537).is_err());
        for (a, b) in [(0, 1), (55, 55), (0, 7680), (7680, 0)] {
            let to = Point { x: b, y: a };
            let path = drag_path(Point { x: a, y: b }, to);
            assert!((1..=128).contains(&path.len()));
            assert_eq!(path.last(), Some(&to));
            assert!(
                path.iter().all(|p| (a.min(b)..=a.max(b)).contains(&p.x)
                    && (a.min(b)..=a.max(b)).contains(&p.y))
            );
        }
    }
}
