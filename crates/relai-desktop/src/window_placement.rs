//! The native shell supplies its own profile, monitor and normal-window geometry.
//! Persistence never receives a renderer path and cannot change a window's flags.
mod monitors;

use relai_mcp::desktop_window_session::{self, Bounds, SessionWriter};
use relai_window_placement::Rect;
use std::path::PathBuf;
use tauri::{Monitor, WebviewWindow};

fn area(m: &Monitor) -> Option<Rect> {
    let scale = m.scale_factor();
    if !scale.is_finite() || scale <= 0. {
        return None;
    }
    let a = m.work_area();
    let rect = Rect {
        x: f64::from(a.position.x) / scale,
        y: f64::from(a.position.y) / scale,
        width: f64::from(a.size.width) / scale,
        height: f64::from(a.size.height) / scale,
    };
    (rect.x.is_finite()
        && rect.y.is_finite()
        && rect.width.is_finite()
        && rect.width > 0.
        && rect.height.is_finite()
        && rect.height > 0.)
        .then_some(rect)
}

fn rect(b: Bounds) -> Rect {
    Rect {
        x: b.x,
        y: b.y,
        width: b.width,
        height: b.height,
    }
}
pub(crate) struct Session {
    writer: Option<SessionWriter>,
    #[cfg(feature = "desktop-smoke")]
    pub(crate) evidence: (Option<Bounds>, Rect),
}

impl Session {
    pub(crate) fn start(app: &tauri::App, profile: Option<PathBuf>) -> (Self, Rect) {
        // Smoke builds supply only sibling directories under the fresh fixture.
        let (profile, saved) = match profile {
            Some(profile) => match desktop_window_session::restore_native(&profile) {
                Ok(saved) => (Some(profile), saved),
                Err(_) => (None, None),
            },
            None => (None, None),
        };
        let primary = app.primary_monitor().ok().flatten().and_then(|m| area(&m));
        let initial = monitors::initial_bounds(primary, saved.map(rect), || {
            app.available_monitors()
                .unwrap_or_default()
                .into_iter()
                .filter_map(|m| area(&m))
        });
        let writer = profile.and_then(|p| SessionWriter::start(p, saved).ok());
        (
            Self {
                writer,
                #[cfg(feature = "desktop-smoke")]
                evidence: (saved, initial),
            },
            initial,
        )
    }
    pub(crate) fn observe(&self, win: &WebviewWindow) {
        let Some(writer) = &self.writer else { return };
        // Never replace the last normal bounds with minimized/maximized/fullscreen size.
        if !matches!(
            (win.is_minimized(), win.is_maximized(), win.is_fullscreen()),
            (Ok(false), Ok(false), Ok(false))
        ) {
            return;
        }
        let (Ok(pos), Ok(size), Ok(scale)) =
            (win.outer_position(), win.inner_size(), win.scale_factor())
        else {
            return;
        };
        if !scale.is_finite() || scale <= 0. || size.width == 0 || size.height == 0 {
            return;
        }
        writer.observe(Bounds {
            x: f64::from(pos.x) / scale,
            y: f64::from(pos.y) / scale,
            width: f64::from(size.width) / scale,
            height: f64::from(size.height) / scale,
        });
    }
    pub(crate) fn finish(&self) {
        if let Some(writer) = &self.writer {
            writer.finish()
        }
    }
}
