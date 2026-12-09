//! Select a real desktop work area before applying the canonical native clamp.
use relai_window_placement::{Rect, Surface, place_for};

pub(super) fn initial_bounds<I: IntoIterator<Item = Rect>>(
    primary: Option<Rect>,
    saved: Option<Rect>,
    available: impl FnOnce() -> I,
) -> Rect {
    let mut selected = primary;
    if saved.is_some() || selected.is_none() {
        let overlap = |area: Rect| {
            saved.map_or(0., |b| {
                ((area.x + area.width).min(b.x + b.width) - area.x.max(b.x)).max(0.)
                    * ((area.y + area.height).min(b.y + b.height) - area.y.max(b.y)).max(0.)
            })
        };
        let mut best = selected.map_or(0., overlap);
        for area in available() {
            let score = overlap(area);
            // Prefer the designated primary on a tie. With no primary, choose
            // a stable real area even when the saved window matches no display.
            let key = |r: Rect| (r.y, r.x, r.width, r.height);
            if selected.is_none_or(|prior| {
                score > best || (primary.is_none() && score == best && key(area) < key(prior))
            }) {
                selected = Some(area);
                best = score;
            }
        }
    }
    place_for(Surface::Native, selected, saved)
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
    fn absent_primary_uses_real_area_on_fresh_and_offscreen_restore() {
        let left = r(-800., 24., 800., 520.);
        let right = r(0., 24., 1280., 720.);
        let fitted = r(-784., 40., 768., 488.);
        let old = r(1000000., 1000000., 934., 623.);
        for displays in [[left, right], [right, left]] {
            assert_eq!(initial_bounds(None, None, || displays), fitted);
            assert_eq!(initial_bounds(None, Some(old), || displays), fitted);
        }
        let compact = r(30., 45., 650., 450.);
        assert_eq!(
            initial_bounds(None, Some(compact), || [left, right]),
            compact
        );
    }

    #[test]
    fn known_primary_and_no_display_fallback_keep_existing_behavior() {
        let primary = r(0., 0., 1280., 720.);
        let other = r(-800., 24., 800., 520.);
        let away = Some(r(8000., 7000., 650., 450.));
        assert_eq!(
            initial_bounds(Some(primary), away, || [other]),
            r(614., 254., 650., 450.)
        );
        assert_eq!(
            initial_bounds(Some(primary), None, || -> [Rect; 0] {
                panic!("fresh placement already has a valid primary")
            }),
            r(128., 60., 1024., 600.)
        );
        assert_eq!(initial_bounds(None, None, || []), r(144., 90., 1152., 720.));
    }
}
