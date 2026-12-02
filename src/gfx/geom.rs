//! Geometry in logical pixels.
//!
//! All UI code works in logical pixels (f32). The canvas multiplies by the
//! surface scale when it rasterizes, so layout stays identical at 1x, 2x and
//! fractional scales. Layout values are kept on whole logical pixels wherever
//! possible so edges land on the device grid.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub const fn pt(x: f32, y: f32) -> Point {
    Point { x, y }
}

impl std::ops::Add for Point {
    type Output = Point;
    fn add(self, o: Point) -> Point {
        pt(self.x + o.x, self.y + o.y)
    }
}

impl std::ops::Sub for Point {
    type Output = Point;
    fn sub(self, o: Point) -> Point {
        pt(self.x - o.x, self.y - o.y)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

pub const fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect { x, y, w, h }
}

impl Rect {
    pub const ZERO: Rect = rect(0.0, 0.0, 0.0, 0.0);

    pub fn from_ltrb(l: f32, t: f32, r: f32, b: f32) -> Rect {
        rect(l, t, (r - l).max(0.0), (b - t).max(0.0))
    }

    /// Rectangle spanned by two arbitrary corner points.
    pub fn from_points(a: Point, b: Point) -> Rect {
        Rect::from_ltrb(a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }

    pub fn from_center(c: Point, w: f32, h: f32) -> Rect {
        rect(c.x - w / 2.0, c.y - h / 2.0, w, h)
    }

    pub fn left(&self) -> f32 {
        self.x
    }
    pub fn top(&self) -> f32 {
        self.y
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn center(&self) -> Point {
        pt(self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn cx(&self) -> f32 {
        self.x + self.w / 2.0
    }
    pub fn cy(&self) -> f32 {
        self.y + self.h / 2.0
    }
    pub fn min(&self) -> Point {
        pt(self.x, self.y)
    }
    pub fn max(&self) -> Point {
        pt(self.right(), self.bottom())
    }
    pub fn is_empty(&self) -> bool {
        self.w <= 0.0 || self.h <= 0.0
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x < self.right() && p.y >= self.y && p.y < self.bottom()
    }

    /// Shrink on every side (negative grows).
    pub fn inset(&self, d: f32) -> Rect {
        self.inset_xy(d, d)
    }

    pub fn inset_xy(&self, dx: f32, dy: f32) -> Rect {
        rect(
            self.x + dx,
            self.y + dy,
            (self.w - 2.0 * dx).max(0.0),
            (self.h - 2.0 * dy).max(0.0),
        )
    }

    pub fn outset(&self, d: f32) -> Rect {
        self.inset(-d)
    }

    pub fn translate(&self, dx: f32, dy: f32) -> Rect {
        rect(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn intersect(&self, o: &Rect) -> Rect {
        Rect::from_ltrb(
            self.x.max(o.x),
            self.y.max(o.y),
            self.right().min(o.right()),
            self.bottom().min(o.bottom()),
        )
    }

    pub fn union(&self, o: &Rect) -> Rect {
        if self.is_empty() {
            return *o;
        }
        if o.is_empty() {
            return *self;
        }
        Rect::from_ltrb(
            self.x.min(o.x),
            self.y.min(o.y),
            self.right().max(o.right()),
            self.bottom().max(o.bottom()),
        )
    }

    pub fn round(&self) -> Rect {
        let l = self.x.round();
        let t = self.y.round();
        Rect::from_ltrb(l, t, self.right().round(), self.bottom().round())
    }

    // --- Rect-cut layout -------------------------------------------------
    // Each `cut_*` slices a strip off one side, shrinks `self` to what is
    // left, and returns the strip. Laying out a row is then a sequence of
    // cuts, with no manual x-offset arithmetic to get wrong.

    pub fn cut_left(&mut self, w: f32) -> Rect {
        let w = w.min(self.w);
        let out = rect(self.x, self.y, w, self.h);
        self.x += w;
        self.w -= w;
        out
    }

    pub fn cut_right(&mut self, w: f32) -> Rect {
        let w = w.min(self.w);
        self.w -= w;
        rect(self.x + self.w, self.y, w, self.h)
    }

    pub fn cut_top(&mut self, h: f32) -> Rect {
        let h = h.min(self.h);
        let out = rect(self.x, self.y, self.w, h);
        self.y += h;
        self.h -= h;
        out
    }

    pub fn cut_bottom(&mut self, h: f32) -> Rect {
        let h = h.min(self.h);
        self.h -= h;
        rect(self.x, self.y + self.h, self.w, h)
    }

    /// A `w` x `h` box centered inside this rect, snapped to whole pixels.
    pub fn centered(&self, w: f32, h: f32) -> Rect {
        rect(
            (self.x + (self.w - w) / 2.0).round(),
            (self.y + (self.h - h) / 2.0).round(),
            w,
            h,
        )
    }

    /// Vertically centered strip of height `h`.
    pub fn vcenter(&self, h: f32) -> Rect {
        rect(self.x, (self.y + (self.h - h) / 2.0).round(), self.w, h)
    }
}

/// Fit `(w, h)` inside `(max_w, max_h)` preserving aspect ratio; never
/// upscales beyond `max_scale`.
pub fn fit_size(w: f32, h: f32, max_w: f32, max_h: f32, max_scale: f32) -> (f32, f32) {
    if w <= 0.0 || h <= 0.0 {
        return (0.0, 0.0);
    }
    let s = (max_w / w).min(max_h / h).min(max_scale);
    ((w * s).round().max(1.0), (h * s).round().max(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_partition_the_rect() {
        let mut r = rect(10.0, 20.0, 100.0, 40.0);
        let a = r.cut_left(30.0);
        let b = r.cut_right(20.0);
        assert_eq!(a, rect(10.0, 20.0, 30.0, 40.0));
        assert_eq!(b, rect(90.0, 20.0, 20.0, 40.0));
        assert_eq!(r, rect(40.0, 20.0, 50.0, 40.0));
        let t = r.cut_top(10.0);
        assert_eq!(t, rect(40.0, 20.0, 50.0, 10.0));
        assert_eq!(r, rect(40.0, 30.0, 50.0, 30.0));
    }

    #[test]
    fn fit_preserves_aspect() {
        assert_eq!(fit_size(1920.0, 1080.0, 640.0, 640.0, 1.0), (640.0, 360.0));
        assert_eq!(fit_size(100.0, 50.0, 640.0, 640.0, 1.0), (100.0, 50.0));
    }
}
