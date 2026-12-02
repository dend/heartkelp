//! Region selection geometry: handles, hit-testing and drag maths.
//!
//! Pure functions over rectangles in overlay-local logical pixels; the
//! overlay screen in `chrome.rs` turns pointer input into [`Drag`]s and
//! draws the result. Selections are always whole pixels, at least
//! [`MIN_SIZE`] on a side, and inside the overlay.

use crate::gfx::{Point, Rect, pt, rect};
use crate::platform::CursorIcon;

/// Smallest selectable region, logical pixels.
pub const MIN_SIZE: f32 = 16.0;
/// Pointer distance within which a handle is grabbed.
pub const HANDLE_REACH: f32 = 10.0;
/// A press-and-release that moves less than this is a click, not a drag.
pub const DRAG_THRESHOLD: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    NW,
    N,
    NE,
    E,
    SE,
    S,
    SW,
    W,
}

pub const HANDLES: [Handle; 8] = [
    Handle::NW,
    Handle::N,
    Handle::NE,
    Handle::E,
    Handle::SE,
    Handle::S,
    Handle::SW,
    Handle::W,
];

impl Handle {
    /// Which edges this handle moves: (left, top, right, bottom).
    fn edges(self) -> (bool, bool, bool, bool) {
        match self {
            Handle::NW => (true, true, false, false),
            Handle::N => (false, true, false, false),
            Handle::NE => (false, true, true, false),
            Handle::E => (false, false, true, false),
            Handle::SE => (false, false, true, true),
            Handle::S => (false, false, false, true),
            Handle::SW => (true, false, false, true),
            Handle::W => (true, false, false, false),
        }
    }

    pub fn position(self, r: Rect) -> Point {
        let (l, t, rt, b) = (r.x, r.y, r.right(), r.bottom());
        match self {
            Handle::NW => pt(l, t),
            Handle::N => pt(r.cx(), t),
            Handle::NE => pt(rt, t),
            Handle::E => pt(rt, r.cy()),
            Handle::SE => pt(rt, b),
            Handle::S => pt(r.cx(), b),
            Handle::SW => pt(l, b),
            Handle::W => pt(l, r.cy()),
        }
    }

    pub fn cursor(self) -> CursorIcon {
        match self {
            Handle::NW | Handle::SE => CursorIcon::NwseResize,
            Handle::NE | Handle::SW => CursorIcon::NeswResize,
            Handle::N | Handle::S => CursorIcon::NsResize,
            Handle::E | Handle::W => CursorIcon::EwResize,
        }
    }
}

/// The handle under `p`, preferring the nearest.
pub fn hit_handle(r: Rect, p: Point) -> Option<Handle> {
    HANDLES
        .iter()
        .map(|h| {
            let c = h.position(r);
            (*h, ((p.x - c.x).powi(2) + (p.y - c.y).powi(2)).sqrt())
        })
        .filter(|(_, d)| *d <= HANDLE_REACH)
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(h, _)| h)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drag {
    /// Rubber-banding a new selection from `anchor`.
    New { anchor: Point },
    /// Moving the selection; `grab` is the pointer's offset inside it.
    Move { grab: Point, size: (f32, f32) },
    /// Dragging one handle of `start`.
    Resize {
        handle: Handle,
        start: Rect,
        origin: Point,
    },
}

/// What a press at `p` begins, given the current selection.
pub fn begin_drag(selection: Option<Rect>, p: Point) -> Drag {
    if let Some(r) = selection {
        if let Some(handle) = hit_handle(r, p) {
            return Drag::Resize {
                handle,
                start: r,
                origin: p,
            };
        }
        if r.contains(p) {
            return Drag::Move {
                grab: pt(p.x - r.x, p.y - r.y),
                size: (r.w, r.h),
            };
        }
    }
    Drag::New { anchor: p }
}

/// The selection for `drag` with the pointer now at `p`.
pub fn apply_drag(drag: Drag, p: Point, bounds: Rect) -> Rect {
    let clamp_x = |x: f32| x.clamp(bounds.x, bounds.right());
    let clamp_y = |y: f32| y.clamp(bounds.y, bounds.bottom());
    match drag {
        Drag::New { anchor } => {
            let a = pt(clamp_x(anchor.x), clamp_y(anchor.y));
            let b = pt(clamp_x(p.x), clamp_y(p.y));
            Rect::from_points(a, b).round()
        }
        Drag::Move { grab, size } => {
            let x = (p.x - grab.x).clamp(bounds.x, (bounds.right() - size.0).max(bounds.x));
            let y = (p.y - grab.y).clamp(bounds.y, (bounds.bottom() - size.1).max(bounds.y));
            rect(x.round(), y.round(), size.0, size.1)
        }
        Drag::Resize {
            handle,
            start,
            origin,
        } => {
            let (dx, dy) = (p.x - origin.x, p.y - origin.y);
            let (ml, mt, mr, mb) = handle.edges();
            let (mut l, mut t, mut r, mut b) = (start.x, start.y, start.right(), start.bottom());
            // An edge stops MIN_SIZE short of the opposite one rather than
            // crossing it.
            if ml {
                l = clamp_x(l + dx).min(r - MIN_SIZE);
            }
            if mr {
                r = clamp_x(r + dx).max(l + MIN_SIZE);
            }
            if mt {
                t = clamp_y(t + dy).min(b - MIN_SIZE);
            }
            if mb {
                b = clamp_y(b + dy).max(t + MIN_SIZE);
            }
            Rect::from_ltrb(l, t, r, b).round()
        }
    }
}

/// [`apply_drag`] with the result held to a fixed shape: `ratio` is width
/// over height. Corners scale from the opposite corner, edges scale about
/// the middle of the side they move, and nothing leaves `bounds`.
pub fn apply_drag_ratio(drag: Drag, p: Point, bounds: Rect, ratio: f32) -> Rect {
    let ratio = ratio.max(0.01);
    // Grow from `anchor` towards (`sx`, `sy`) to the wanted size, held to
    // the ratio and to whatever room there is in that direction.
    let grow = |anchor: Point, sx: f32, sy: f32, w: f32, h: f32| -> Rect {
        let (mut w, mut h) = if w / ratio > h {
            (w, w / ratio)
        } else {
            (h * ratio, h)
        };
        let room_w = if sx > 0.0 {
            bounds.right() - anchor.x
        } else {
            anchor.x - bounds.x
        };
        let room_h = if sy > 0.0 {
            bounds.bottom() - anchor.y
        } else {
            anchor.y - bounds.y
        };
        let k = (room_w / w.max(1e-3))
            .min(room_h / h.max(1e-3))
            .clamp(0.0, 1.0);
        w *= k;
        h *= k;
        Rect::from_points(anchor, pt(anchor.x + sx * w, anchor.y + sy * h)).round()
    };
    match drag {
        Drag::Move { .. } => apply_drag(drag, p, bounds),
        Drag::New { anchor } => {
            let a = pt(
                anchor.x.clamp(bounds.x, bounds.right()),
                anchor.y.clamp(bounds.y, bounds.bottom()),
            );
            let (dx, dy) = (p.x - a.x, p.y - a.y);
            grow(
                a,
                if dx < 0.0 { -1.0 } else { 1.0 },
                if dy < 0.0 { -1.0 } else { 1.0 },
                dx.abs(),
                dy.abs(),
            )
        }
        Drag::Resize { handle, start, .. } => {
            let free = apply_drag(drag, p, bounds);
            let (ml, mt, mr, mb) = handle.edges();
            let min = MIN_SIZE.max(MIN_SIZE * ratio).max(MIN_SIZE / ratio);
            match (ml || mr, mt || mb) {
                // A corner: the opposite corner stays put.
                (true, true) => {
                    let anchor = pt(
                        if ml { start.right() } else { start.x },
                        if mt { start.bottom() } else { start.y },
                    );
                    grow(
                        anchor,
                        if ml { -1.0 } else { 1.0 },
                        if mt { -1.0 } else { 1.0 },
                        free.w.max(min),
                        free.h.max(min),
                    )
                }
                // Left or right edge: height follows, centred on the row.
                (true, false) => {
                    let cy = start.cy();
                    let room = 2.0 * (cy - bounds.y).min(bounds.bottom() - cy);
                    let w = free.w.max(min).min(room * ratio);
                    let h = w / ratio;
                    let x = if ml { start.right() - w } else { start.x };
                    rect(x, cy - h / 2.0, w, h).round()
                }
                // Top or bottom edge: width follows, centred on the column.
                _ => {
                    let cx = start.cx();
                    let room = 2.0 * (cx - bounds.x).min(bounds.right() - cx);
                    let h = free.h.max(min).min(room / ratio);
                    let w = h * ratio;
                    let y = if mt { start.bottom() - h } else { start.y };
                    rect(cx - w / 2.0, y, w, h).round()
                }
            }
        }
    }
}

/// The largest rectangle of shape `ratio` (width over height) that fits
/// inside `r`, centred in it.
pub fn fit_ratio(r: Rect, ratio: f32) -> Rect {
    let ratio = ratio.max(0.01);
    let (w, h) = if r.w / r.h.max(1e-3) > ratio {
        (r.h * ratio, r.h)
    } else {
        (r.w, r.w / ratio)
    };
    rect(r.x + (r.w - w) / 2.0, r.y + (r.h - h) / 2.0, w, h).round()
}

/// Whether a finished rubber-band is big enough to count as a selection.
pub fn is_valid(r: Rect) -> bool {
    r.w >= MIN_SIZE && r.h >= MIN_SIZE
}

/// Move a selection by whole pixels, staying inside `bounds`.
pub fn nudge(r: Rect, dx: f32, dy: f32, bounds: Rect) -> Rect {
    let x = (r.x + dx).clamp(bounds.x, (bounds.right() - r.w).max(bounds.x));
    let y = (r.y + dy).clamp(bounds.y, (bounds.bottom() - r.h).max(bounds.y));
    rect(x, y, r.w, r.h)
}

/// Fit a remembered selection into the current overlay.
pub fn fit_into(r: Rect, bounds: Rect) -> Option<Rect> {
    let c = r.intersect(&bounds).round();
    is_valid(c).then_some(c)
}

/// Where a floating bar of `size` goes relative to the selection: centred
/// just below it, else just above, else inside along the bottom edge.
pub fn place_bar(selection: Rect, bounds: Rect, size: (f32, f32), gap: f32) -> Rect {
    let x = (selection.cx() - size.0 / 2.0)
        .clamp(
            bounds.x + gap,
            (bounds.right() - size.0 - gap).max(bounds.x + gap),
        )
        .round();
    let below = selection.bottom() + gap;
    let above = selection.y - gap - size.1;
    let y = if below + size.1 + gap <= bounds.bottom() {
        below
    } else if above >= bounds.y + gap {
        above
    } else {
        selection.bottom() - size.1 - gap
    };
    rect(x, y.round(), size.0, size.1)
}

#[cfg(test)]
mod tests {
    use super::*;

    const BOUNDS: Rect = rect(0.0, 0.0, 1000.0, 600.0);

    fn shape(r: Rect) -> f32 {
        r.w / r.h
    }

    #[test]
    fn locked_drags_keep_their_shape_and_stay_in_bounds() {
        let inside =
            |r: Rect| r.x >= 0.0 && r.y >= 0.0 && r.right() <= 1000.0 && r.bottom() <= 600.0;
        for ratio in [16.0 / 9.0, 1.0, 9.0 / 16.0] {
            // New, in every direction, including far outside the bounds.
            for target in [
                pt(700.0, 500.0),
                pt(100.0, 80.0),
                pt(5000.0, 300.0),
                pt(-400.0, 4000.0),
            ] {
                let r = apply_drag_ratio(
                    Drag::New {
                        anchor: pt(400.0, 300.0),
                    },
                    target,
                    BOUNDS,
                    ratio,
                );
                assert!(inside(r), "{r:?}");
                assert!((shape(r) - ratio).abs() < 0.03, "{ratio}: {r:?}");
            }
            // Every handle, dragged outwards a long way and inwards.
            let start = fit_ratio(rect(300.0, 200.0, 320.0, 180.0), ratio);
            for handle in HANDLES {
                let origin = handle.position(start);
                for delta in [pt(900.0, 700.0), pt(-900.0, -700.0), pt(30.0, -20.0)] {
                    let drag = Drag::Resize {
                        handle,
                        start,
                        origin,
                    };
                    let r = apply_drag_ratio(drag, origin + delta, BOUNDS, ratio);
                    assert!(inside(r), "{handle:?} {delta:?}: {r:?}");
                    assert!((shape(r) - ratio).abs() < 0.08, "{handle:?} {ratio}: {r:?}");
                    assert!(
                        r.w >= MIN_SIZE - 1.0 && r.h >= MIN_SIZE - 1.0,
                        "{handle:?}: {r:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_locked_corner_drag_pivots_on_the_opposite_corner() {
        let start = rect(200.0, 100.0, 320.0, 180.0);
        let drag = Drag::Resize {
            handle: Handle::SE,
            start,
            origin: pt(520.0, 280.0),
        };
        let r = apply_drag_ratio(drag, pt(600.0, 300.0), BOUNDS, 16.0 / 9.0);
        assert_eq!((r.x, r.y), (200.0, 100.0));
        assert_eq!((r.w, r.h), (400.0, 225.0));
        let drag = Drag::Resize {
            handle: Handle::NW,
            start,
            origin: pt(200.0, 100.0),
        };
        let r = apply_drag_ratio(drag, pt(120.0, 80.0), BOUNDS, 16.0 / 9.0);
        assert_eq!((r.right(), r.bottom()), (520.0, 280.0));
    }

    #[test]
    fn fit_ratio_is_the_largest_centred_rectangle() {
        let r = fit_ratio(rect(0.0, 0.0, 1000.0, 600.0), 1.0);
        assert_eq!(r, rect(200.0, 0.0, 600.0, 600.0));
        let r = fit_ratio(rect(100.0, 100.0, 300.0, 600.0), 16.0 / 9.0);
        assert_eq!((r.x, r.w), (100.0, 300.0));
        assert_eq!(r.cy(), 400.0);
    }

    #[test]
    fn rubber_band_works_in_any_direction_and_stays_in_bounds() {
        let d = Drag::New {
            anchor: pt(300.0, 300.0),
        };
        assert_eq!(
            apply_drag(d, pt(100.0, 120.0), BOUNDS),
            rect(100.0, 120.0, 200.0, 180.0)
        );
        assert_eq!(
            apply_drag(d, pt(5000.0, -50.0), BOUNDS),
            rect(300.0, 0.0, 700.0, 300.0)
        );
    }

    #[test]
    fn moving_keeps_size_and_stops_at_edges() {
        let r = rect(100.0, 100.0, 200.0, 100.0);
        let d = begin_drag(Some(r), pt(150.0, 150.0));
        assert!(matches!(d, Drag::Move { .. }));
        assert_eq!(
            apply_drag(d, pt(160.0, 170.0), BOUNDS),
            rect(110.0, 120.0, 200.0, 100.0)
        );
        assert_eq!(
            apply_drag(d, pt(5000.0, 5000.0), BOUNDS),
            rect(800.0, 500.0, 200.0, 100.0)
        );
    }

    #[test]
    fn resizing_never_inverts_or_shrinks_below_minimum() {
        let r = rect(100.0, 100.0, 200.0, 100.0);
        let d = begin_drag(Some(r), pt(300.0, 200.0)); // SE corner
        assert!(matches!(
            d,
            Drag::Resize {
                handle: Handle::SE,
                ..
            }
        ));
        assert_eq!(
            apply_drag(d, pt(350.0, 260.0), BOUNDS),
            rect(100.0, 100.0, 250.0, 160.0)
        );
        let squashed = apply_drag(d, pt(-500.0, -500.0), BOUNDS);
        assert_eq!(squashed, rect(100.0, 100.0, MIN_SIZE, MIN_SIZE));
        // An edge handle only moves its own edge.
        let d = Drag::Resize {
            handle: Handle::W,
            start: r,
            origin: pt(100.0, 150.0),
        };
        assert_eq!(
            apply_drag(d, pt(60.0, 400.0), BOUNDS),
            rect(60.0, 100.0, 240.0, 100.0)
        );
    }

    #[test]
    fn nearest_handle_wins() {
        let r = rect(100.0, 100.0, 18.0, 200.0);
        // Between NW and N on a narrow box: N's centre is closer.
        assert_eq!(hit_handle(r, pt(108.0, 97.0)), Some(Handle::N));
        // The middle of a roomy selection is nobody's handle.
        assert_eq!(
            hit_handle(rect(100.0, 100.0, 400.0, 300.0), pt(300.0, 250.0)),
            None
        );
    }

    #[test]
    fn bar_prefers_below_then_above_then_inside() {
        let size = (240.0, 44.0);
        let below = place_bar(rect(100.0, 100.0, 400.0, 200.0), BOUNDS, size, 12.0);
        assert_eq!(below.y, 312.0);
        let above = place_bar(rect(100.0, 380.0, 400.0, 200.0), BOUNDS, size, 12.0);
        assert_eq!(above.y, 380.0 - 12.0 - 44.0);
        let inside = place_bar(rect(0.0, 0.0, 1000.0, 600.0), BOUNDS, size, 12.0);
        assert_eq!(inside.y, 600.0 - 44.0 - 12.0);
        // Never pushed off the side.
        let edge = place_bar(rect(0.0, 100.0, 40.0, 40.0), BOUNDS, size, 12.0);
        assert_eq!(edge.x, 12.0);
    }
}
