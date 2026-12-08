//! The window manager supplies physical work-area coordinates and DPI. The same
//! logical-coordinate placement policy also creates/restores Electron dashboards.
use relai_window_placement::{Rect, place};

pub(crate) fn initial(app: &tauri::App) -> Rect {
    let area = app.primary_monitor().ok().flatten().and_then(|monitor| {
        let scale = monitor.scale_factor();
        if !scale.is_finite() || scale <= 0. {
            return None;
        }
        let area = monitor.work_area();
        Some(Rect {
            x: f64::from(area.position.x) / scale,
            y: f64::from(area.position.y) / scale,
            width: f64::from(area.size.width) / scale,
            height: f64::from(area.size.height) / scale,
        })
    });
    place(area, None)
}
