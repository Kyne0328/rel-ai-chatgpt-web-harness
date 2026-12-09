//! Shared by the Tauri dashboard and the canonical relai-mcp desktop backend.
//! Coordinates are logical pixels; this module has no file, screen or window access.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl Rect {
    pub const FALLBACK: Self = Self {
        x: 0.,
        y: 0.,
        width: 1440.,
        height: 900.,
    };
}

fn js_round(v: f64) -> f64 {
    let floor = v.floor();
    let rounded = if v - floor < 0.5 { floor } else { floor + 1. };
    if rounded == 0. {
        0_f64.copysign(v)
    } else {
        rounded
    }
}

/// The file format and monitor clamp are shared. Each shell restores sizes down
/// to the same minimum that its native window permits while it is running.
#[derive(Clone, Copy)]
pub enum Surface {
    Electron,
    Native,
}

impl Surface {
    pub const fn resize_floor(self) -> (f64, f64) {
        match self {
            Self::Electron => (900., 600.),
            Self::Native => (480., 400.),
        }
    }
}

fn axis(
    origin: f64,
    span: f64,
    inset: f64,
    saved: Option<(f64, f64)>,
    horizontal: bool,
    restore_minimum: f64,
) -> (f64, f64) {
    let available = (span - 2. * inset).max(1.);
    let (minimum, maximum, requested): (f64, f64, f64) = match saved {
        None => (
            if horizontal { 1000. } else { 600. },
            if horizontal { 1180_f64 } else { 760_f64 }.min(available),
            span * 0.8,
        ),
        Some((_, n)) => (restore_minimum, available, n),
    };
    let minimum = minimum.min(available);
    let dim = if requested.is_finite() && requested > 0. {
        js_round(requested)
    } else {
        minimum
    };
    let dim = dim.min(maximum).max(minimum);
    let centered = origin + ((span - dim) / 2.).floor();
    let pos = saved.map_or(centered, |(pos, _)| {
        let low = origin + inset;
        let high = origin + span - dim - inset;
        if high < low {
            return centered;
        }
        let p = if pos.is_finite() {
            js_round(pos)
        } else {
            centered
        };
        // Rust's min/max can return either tied zero. JS Math.min/max require
        // -0/+0 respectively even for persisted bounds at the display origin.
        let p = if p == 0. && high == 0. {
            f64::from_bits(p.to_bits() | high.to_bits())
        } else {
            p.min(high)
        };
        if p == 0. && low == 0. {
            f64::from_bits(p.to_bits() & low.to_bits())
        } else {
            p.max(low)
        }
    });
    (pos, dim)
}

pub fn place(area: Option<Rect>, saved: Option<Rect>) -> Rect {
    place_for(Surface::Electron, area, saved)
}

pub fn place_for(surface: Surface, area: Option<Rect>, saved: Option<Rect>) -> Rect {
    let (min_width, min_height) = surface.resize_floor();
    let area = area
        .filter(|a| a.width.is_finite() && a.height.is_finite() && a.width > 0. && a.height > 0.)
        .unwrap_or(Rect::FALLBACK);
    let inset = (area.width.min(area.height) / 4.).floor().min(16.);
    let origin = |n: f64| if n.is_finite() { n } else { 0. };
    let (x, width) = axis(
        origin(area.x),
        area.width,
        inset,
        saved.map(|r| (r.x, r.width)),
        true,
        min_width,
    );
    let (y, height) = axis(
        origin(area.y),
        area.height,
        inset,
        saved.map(|r| (r.y, r.height)),
        false,
        min_height,
    );
    Rect {
        x,
        y,
        width,
        height,
    }
}

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::*;
    #[unsafe(no_mangle)]
    pub extern "C" fn abi_version() -> i32 {
        1
    }
    // Scalar-only ABI: no heap ownership or mutable shared output.
    #[unsafe(no_mangle)]
    pub extern "C" fn coordinate(
        index: u32,
        restore: u32,
        ax: f64,
        ay: f64,
        aw: f64,
        ah: f64,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> f64 {
        let r = place(
            Some(Rect {
                x: ax,
                y: ay,
                width: aw,
                height: ah,
            }),
            (restore == 1).then_some(Rect {
                x,
                y,
                width,
                height,
            }),
        );
        match index {
            0 => r.x,
            1 => r.y,
            2 => r.width,
            3 => r.height,
            _ => f64::NAN,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(x: f64, y: f64, width: f64, height: f64) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }
    #[test]
    fn default_centers_and_fits_the_work_area() {
        assert_eq!(place(None, None), r(144., 90., 1152., 720.));
        assert_eq!(
            place(Some(r(0., 24., 800., 540.)), None),
            r(16., 40., 768., 508.)
        );
    }
    #[test]
    fn compact_native_resize_survives_reopen_without_changing_stock() {
        let saved = Some(r(40., 55., 650., 450.));
        let roomy = Some(r(0., 0., 1600., 1000.));
        assert_eq!(place_for(Surface::Native, roomy, saved), saved.unwrap());
        assert_eq!(place(roomy, saved), r(40., 55., 900., 600.));
        assert_eq!(place_for(Surface::Native, roomy, None), place(roomy, None));
        let small = Some(r(-460., 20., 460., 380.));
        assert_eq!(
            place_for(Surface::Native, small, saved),
            r(-444., 36., 428., 348.)
        );
        assert_eq!(
            place_for(Surface::Native, roomy, Some(r(20., 25., 40., 5.))),
            r(20., 25., 480., 400.)
        );
    }
    #[test]
    fn restored_window_clamps_to_its_monitor_and_matches_negative_rounding() {
        let monitor = Some(r(-1920., -60., 1920., 1080.));
        assert_eq!(
            place(monitor, Some(r(-1500.5, 9.5, 12., 20.))),
            r(-1500., 10., 900., 600.)
        );
        assert_eq!(
            place(monitor, Some(r(9999., 9999., 3000., 3000.))),
            r(-1904., -44., 1888., 1048.)
        );
    }
}
