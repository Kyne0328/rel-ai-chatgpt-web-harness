//! One authenticated Computer turn. The authorized window and process stay
//! pinned throughout a wait; public arguments cannot rediscover or switch it.
use super::{
    Apartment, ELEMENT_LIMIT, Observation, OwnedTarget, Perception, PhysicalDpi, STALE,
    UNAVAILABLE, WindowIdentity, before_deadline, capture, observe_held,
    visual_wait::{self, INVALID, Plan, Wait},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Copy)]
pub(crate) enum VisualAction<'a> {
    Observe {
        perception: Perception,
        max: usize,
    },
    Screenshot,
    WaitForChange {
        timeout_ms: u64,
        poll_ms: u64,
        // Session-owned sourceSha256, never a caller-supplied digest.
        previous: Option<&'a str>,
    },
    WaitForStable {
        timeout_ms: u64,
        poll_ms: u64,
        stable_ms: u64,
    },
}

impl Observation {
    /// The authenticated host pairs this source image with its own target
    /// receipt, applies the requested profile and updates its scoped ID cache.
    /// A native failure must not select the old PowerShell implementation.
    pub(crate) fn into_host_value(self) -> Result<Value, &'static str> {
        let Self { mut semantic, png } = self;
        if let Some(png) = png {
            let provenance = &semantic["capture"];
            let width = provenance["windowWidth"].as_u64().ok_or(UNAVAILABLE)?;
            let height = provenance["windowHeight"].as_u64().ok_or(UNAVAILABLE)?;
            semantic["image"] = json!({
                "mimeType": "image/png", "data": STANDARD.encode(&png),
                "bytes": png.len(), "width":width, "height":height, "provenance":provenance,
            });
        }
        Ok(semantic)
    }
}

fn sample(
    app: &str,
    target: &OwnedTarget<'_>,
    display: Option<&str>,
    provider: &mut capture::Series,
    deadline: Instant,
    canceled: &impl Fn() -> bool,
    recheck: &mut dyn FnMut() -> Result<(), &'static str>,
) -> Result<(String, Observation), &'static str> {
    before_deadline(deadline, canceled)?;
    target.verify()?;
    recheck()?;
    let deadline = deadline.min(Instant::now() + Duration::from_secs(5));
    let frame = provider.sample(target, deadline, canceled, recheck)?;
    let geometry = frame.verify(target, display)?;
    let png = frame.png(deadline, canceled)?;
    let identity = target.expected;
    let key = visual_wait::image_key(
        &png,
        &identity.window_id,
        identity.process.process_id,
        &identity.process.process_started_at,
        &geometry.display_id,
        (geometry.x, geometry.y, geometry.width, geometry.height),
    )?;
    let provenance = frame.provenance_on(app, target, display)?;
    if provenance["displayId"] != geometry.display_id
        || provenance["originX"] != geometry.x
        || provenance["originY"] != geometry.y
    {
        return Err(STALE);
    }
    before_deadline(deadline, canceled)?;
    recheck()?;
    Ok((
        key,
        Observation {
            semantic: json!({ "capture": provenance, "engine": provenance["method"] }),
            png: Some(png),
        },
    ))
}

pub(crate) fn visual(
    app: &str,
    expected: &WindowIdentity,
    display: Option<&str>,
    action: VisualAction<'_>,
    deadline: Instant,
    canceled: impl Fn() -> bool,
    before_effect: &mut dyn FnMut() -> Result<(), &'static str>,
    recheck: &mut dyn FnMut() -> Result<(), &'static str>,
) -> Result<Observation, &'static str> {
    if app.trim().is_empty()
        || app.encode_utf16().count() > 240
        || app.chars().any(char::is_control)
        || display
            .is_some_and(|id| id.is_empty() || id.len() > 200 || id.chars().any(char::is_control))
    {
        return Err(INVALID);
    }
    let plan = match action {
        VisualAction::WaitForChange {
            timeout_ms,
            poll_ms,
            previous,
        } => Some(Plan::new(timeout_ms, poll_ms, Wait::Change { previous })?),
        VisualAction::WaitForStable {
            timeout_ms,
            poll_ms,
            stable_ms,
        } => Some(Plan::new(timeout_ms, poll_ms, Wait::Stable { stable_ms })?),
        VisualAction::Observe { max, .. } if !(1..=ELEMENT_LIMIT).contains(&max) => {
            return Err(INVALID);
        }
        _ => None,
    };
    // Wait timeout excludes initial capture and the final requested sample.
    // Neither a slow provider nor sleep may extend the admitting owner's lease.
    let deadline =
        deadline.min(Instant::now() + Duration::from_secs(if plan.is_some() { 40 } else { 8 }));
    before_deadline(deadline, &canceled)?;
    let _apartment = Apartment::open()?;
    let _dpi = PhysicalDpi::open()?;
    let target = OwnedTarget::open(expected)?;
    before_deadline(deadline, &canceled)?;
    before_effect()?;
    let mut provider = capture::Series::default();
    let result = if let VisualAction::Observe { perception, max } = action {
        observe_held(
            app, &target, display, perception, max, deadline, &canceled, recheck,
        )?
    } else {
        let mut capture = || {
            sample(
                app,
                &target,
                display,
                &mut provider,
                deadline,
                &canceled,
                recheck,
            )
        };
        if let Some(plan) = plan {
            let clock = Instant::now();
            let (mut frame, elapsed, stable) = plan.run(
                capture,
                |delay| {
                    let due = (Instant::now() + delay).min(deadline);
                    loop {
                        before_deadline(deadline, &canceled)?;
                        let remaining = due.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            break;
                        }
                        thread::sleep(remaining.min(Duration::from_millis(8)));
                    }
                    Ok(())
                },
                || clock.elapsed(),
            )?;
            frame.semantic["durationMs"] = json!(elapsed);
            if let Some(stable_ms) = stable {
                frame.semantic["stable"] = Value::Bool(true);
                frame.semantic["stableMs"] = json!(stable_ms);
            }
            frame
        } else {
            capture()?.1
        }
    };
    before_deadline(deadline, &canceled)?;
    recheck()?;
    target.verify()?;
    if !result.semantic["capture"].is_null() {
        capture::verify_provenance(&target, display, &result.semantic["capture"])?;
    }
    before_deadline(deadline, &canceled)?;
    Ok(result)
}
