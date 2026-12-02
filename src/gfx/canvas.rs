//! Software canvas over a premultiplied BGRA pixel buffer.
//!
//! The buffer layout is exactly `wl_shm`'s ARGB8888 (bytes B,G,R,A on little
//! endian), which is also the byte order PipeWire delivers screen frames in.
//! tiny-skia thinks in RGBA, so every colour handed to it has R and B
//! swapped — after that it never needs to know, and neither captured frames
//! nor finished buffers are ever swizzled on their way to the compositor.

use tiny_skia as sk;

use super::geom::{Point, Rect, pt};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Color {
    pub const TRANSPARENT: Color = Color::rgba(0, 0, 0, 0);
    pub const BLACK: Color = Color::rgba(0, 0, 0, 255);
    pub const WHITE: Color = Color::rgba(255, 255, 255, 255);

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color {
        Color { r, g, b, a }
    }

    /// Opaque colour from `0xRRGGBB`.
    pub const fn hex(rgb: u32) -> Color {
        Color::rgba((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255)
    }

    /// Same colour with its alpha replaced by `a` (0..=1).
    pub const fn with_alpha(self, a: f32) -> Color {
        Color::rgba(self.r, self.g, self.b, (a * 255.0 + 0.5) as u8)
    }

    /// Same colour with its alpha multiplied by `k` (0..=1).
    pub fn fade(self, k: f32) -> Color {
        Color::rgba(
            self.r,
            self.g,
            self.b,
            (self.a as f32 * k.clamp(0.0, 1.0)).round() as u8,
        )
    }

    /// Linear blend towards `o` (t = 0 → self, t = 1 → o).
    pub fn mix(self, o: Color, t: f32) -> Color {
        let t = t.clamp(0.0, 1.0);
        let l = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Color::rgba(
            l(self.r, o.r),
            l(self.g, o.g),
            l(self.b, o.b),
            l(self.a, o.a),
        )
    }

    /// Premultiplied bytes in buffer order (B, G, R, A).
    pub fn premul_bgra(self) -> [u8; 4] {
        let a = self.a as u32;
        let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        [m(self.b), m(self.g), m(self.r), self.a]
    }

    /// Rec. 601 luma, 0..=255.
    pub fn luma(self) -> u8 {
        ((self.r as u32 * 77 + self.g as u32 * 150 + self.b as u32 * 29) >> 8) as u8
    }

    fn sk(self) -> sk::Color {
        // R and B swapped on purpose: see the module docs.
        sk::Color::from_rgba8(self.b, self.g, self.r, self.a)
    }
}

/// Integer device-pixel clip rectangle (half-open).
#[derive(Clone, Copy, Debug)]
struct Clip {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
}

pub struct Canvas<'a> {
    pm: Option<sk::PixmapMut<'a>>,
    width: u32,
    height: u32,
    scale: f32,
    origin: Point,
    clip: Clip,
}

impl<'a> Canvas<'a> {
    /// Wrap a `width * height * 4` byte buffer of device pixels.
    pub fn new(data: &'a mut [u8], width: u32, height: u32, scale: f32) -> Canvas<'a> {
        let pm = sk::PixmapMut::from_bytes(data, width, height);
        Canvas {
            pm,
            width,
            height,
            scale,
            origin: pt(0.0, 0.0),
            clip: Clip {
                x0: 0,
                y0: 0,
                x1: width as i32,
                y1: height as i32,
            },
        }
    }

    /// A canvas that draws nowhere. UI code runs against it unchanged when a
    /// pass is needed for input handling but nothing can be presented.
    pub fn null(scale: f32) -> Canvas<'static> {
        Canvas {
            pm: None,
            width: 0,
            height: 0,
            scale,
            origin: pt(0.0, 0.0),
            clip: Clip {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            },
        }
    }

    pub fn is_null(&self) -> bool {
        self.pm.is_none()
    }

    /// Buffer size in device pixels.
    pub fn device_size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// A copy of the raw premultiplied BGRA pixels, for caching a finished
    /// backdrop.
    pub fn snapshot(&mut self) -> Option<Vec<u8>> {
        self.pm.as_mut().map(|pm| pm.data_mut().to_vec())
    }

    /// Replace the whole buffer with previously saved pixels. Returns
    /// `false` (and draws nothing) if the sizes differ.
    pub fn restore(&mut self, saved: &[u8]) -> bool {
        let Some(pm) = self.pm.as_mut() else {
            return false;
        };
        let data = pm.data_mut();
        if data.len() != saved.len() {
            return false;
        }
        data.copy_from_slice(saved);
        true
    }

    /// The device-pixel rectangle `r` (logical) covers, clamped to the
    /// buffer: x0, y0, x1, y1.
    pub fn device_rect(&self, r: Rect) -> [u32; 4] {
        let (x0, y0) = self.dev(pt(r.x, r.y));
        let (x1, y1) = self.dev(pt(r.right(), r.bottom()));
        let cx = |v: f32| (v.max(0.0) as u32).min(self.width);
        let cy = |v: f32| (v.max(0.0) as u32).min(self.height);
        [cx(x0.floor()), cy(y0.floor()), cx(x1.ceil()), cy(y1.ceil())]
    }

    /// Copy a device rectangle of raw pixels out into `into` (reusing its
    /// allocation). Returns `false` on a null canvas.
    pub fn copy_out(&mut self, [x0, y0, x1, y1]: [u32; 4], into: &mut Vec<u8>) -> bool {
        let stride = self.width as usize * 4;
        let Some(pm) = self.pm.as_mut() else {
            return false;
        };
        into.clear();
        if x1 <= x0 || y1 <= y0 {
            return true;
        }
        let data = pm.data_mut();
        for y in y0 as usize..y1 as usize {
            into.extend_from_slice(
                &data[y * stride + x0 as usize * 4..y * stride + x1 as usize * 4],
            );
        }
        true
    }

    /// Put back pixels taken with [`copy_out`](Self::copy_out) from the
    /// same rectangle. Returns `false` (drawing nothing) if they do not
    /// fit it.
    pub fn copy_in(&mut self, [x0, y0, x1, y1]: [u32; 4], from: &[u8]) -> bool {
        let stride = self.width as usize * 4;
        let Some(pm) = self.pm.as_mut() else {
            return false;
        };
        if x1 <= x0 || y1 <= y0 || x1 > self.width || y1 > self.height {
            return false;
        }
        let n = (x1 - x0) as usize * 4;
        if from.len() != n * (y1 - y0) as usize {
            return false;
        }
        let data = pm.data_mut();
        for (row, y) in from.chunks_exact(n).zip(y0 as usize..) {
            data[y * stride + x0 as usize * 4..y * stride + x0 as usize * 4 + n]
                .copy_from_slice(row);
        }
        true
    }

    pub fn scale(&self) -> f32 {
        self.scale
    }

    /// Translation applied to everything drawn afterwards (logical px).
    pub fn set_origin(&mut self, origin: Point) {
        self.origin = origin;
    }

    pub fn origin(&self) -> Point {
        self.origin
    }

    /// Restrict blits and text to `r` (logical px). Vector fills are not
    /// clipped; layouts are expected to keep those inside their bounds.
    pub fn set_clip(&mut self, r: Option<Rect>) {
        self.clip = match r {
            None => Clip {
                x0: 0,
                y0: 0,
                x1: self.width as i32,
                y1: self.height as i32,
            },
            Some(r) => {
                let (x0, y0) = self.dev(pt(r.x, r.y));
                let (x1, y1) = self.dev(pt(r.right(), r.bottom()));
                Clip {
                    x0: (x0.round() as i32).clamp(0, self.width as i32),
                    y0: (y0.round() as i32).clamp(0, self.height as i32),
                    x1: (x1.round() as i32).clamp(0, self.width as i32),
                    y1: (y1.round() as i32).clamp(0, self.height as i32),
                }
            }
        };
    }

    /// Logical point → device pixel coordinates.
    pub fn dev(&self, p: Point) -> (f32, f32) {
        (
            (p.x + self.origin.x) * self.scale,
            (p.y + self.origin.y) * self.scale,
        )
    }

    fn ts(&self) -> sk::Transform {
        sk::Transform::from_row(
            self.scale,
            0.0,
            0.0,
            self.scale,
            self.origin.x * self.scale,
            self.origin.y * self.scale,
        )
    }

    fn paint(c: Color) -> sk::Paint<'static> {
        let mut p = sk::Paint::default();
        p.set_color(c.sk());
        p.anti_alias = true;
        p
    }

    /// Replace every pixel of the buffer with `c`.
    pub fn clear(&mut self, c: Color) {
        let Some(pm) = self.pm.as_mut() else { return };
        let px = c.premul_bgra();
        if px == [0, 0, 0, 0] {
            pm.data_mut().fill(0);
        } else {
            for chunk in pm.data_mut().chunks_exact_mut(4) {
                chunk.copy_from_slice(&px);
            }
        }
    }

    pub fn fill_rect(&mut self, r: Rect, c: Color) {
        if c.a == 0 || r.is_empty() {
            return;
        }
        let ts = self.ts();
        let Some(pm) = self.pm.as_mut() else { return };
        if let Some(sr) = sk::Rect::from_xywh(r.x, r.y, r.w, r.h) {
            pm.fill_rect(sr, &Self::paint(c), ts, None);
        }
    }

    pub fn fill_rrect(&mut self, r: Rect, radius: f32, c: Color) {
        if radius <= 0.0 {
            return self.fill_rect(r, c);
        }
        if let Some(path) = rrect_path(r, [radius; 4]) {
            self.fill_path(&path, c);
        }
    }

    /// Rounded rectangle with per-corner radii: top-left, top-right,
    /// bottom-right, bottom-left.
    pub fn fill_rrect_corners(&mut self, r: Rect, radii: [f32; 4], c: Color) {
        if let Some(path) = rrect_path(r, radii) {
            self.fill_path(&path, c);
        }
    }

    /// Stroke drawn entirely inside `r`, so a 1px hairline sits on the
    /// pixel grid instead of straddling it.
    pub fn stroke_rrect(&mut self, r: Rect, radius: f32, width: f32, c: Color) {
        let half = width / 2.0;
        let inner = r.inset(half);
        if inner.is_empty() {
            return;
        }
        if let Some(path) = rrect_path(inner, [(radius - half).max(0.0); 4]) {
            self.stroke_path(&path, width, c);
        }
    }

    pub fn fill_circle(&mut self, center: Point, radius: f32, c: Color) {
        if let Some(path) = sk::PathBuilder::from_circle(center.x, center.y, radius) {
            self.fill_path(&path, c);
        }
    }

    pub fn stroke_circle(&mut self, center: Point, radius: f32, width: f32, c: Color) {
        if let Some(path) = sk::PathBuilder::from_circle(center.x, center.y, radius) {
            self.stroke_path(&path, width, c);
        }
    }

    /// Fill a path given in logical coordinates.
    pub fn fill_path(&mut self, path: &sk::Path, c: Color) {
        if c.a == 0 {
            return;
        }
        let ts = self.ts();
        let Some(pm) = self.pm.as_mut() else { return };
        pm.fill_path(path, &Self::paint(c), sk::FillRule::Winding, ts, None);
    }

    /// Even-odd fill, for shapes with holes described as nested contours.
    pub fn fill_path_even_odd(&mut self, path: &sk::Path, c: Color) {
        if c.a == 0 {
            return;
        }
        let ts = self.ts();
        let Some(pm) = self.pm.as_mut() else { return };
        pm.fill_path(path, &Self::paint(c), sk::FillRule::EvenOdd, ts, None);
    }

    /// Stroke a path with round caps and joins.
    pub fn stroke_path(&mut self, path: &sk::Path, width: f32, c: Color) {
        if c.a == 0 || width <= 0.0 {
            return;
        }
        let ts = self.ts();
        let Some(pm) = self.pm.as_mut() else { return };
        let stroke = sk::Stroke {
            width,
            line_cap: sk::LineCap::Round,
            line_join: sk::LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(path, &Self::paint(c), &stroke, ts, None);
    }

    /// Fill a path defined on its own unit grid: `at` is where the grid's
    /// origin lands and `k` how many logical pixels one grid unit spans.
    pub fn fill_path_scaled(&mut self, path: &sk::Path, at: Point, k: f32, c: Color) {
        if c.a == 0 {
            return;
        }
        let ts = self.ts().pre_translate(at.x, at.y).pre_scale(k, k);
        let Some(pm) = self.pm.as_mut() else { return };
        pm.fill_path(path, &Self::paint(c), sk::FillRule::Winding, ts, None);
    }

    /// Stroke counterpart of [`fill_path_scaled`](Self::fill_path_scaled).
    /// `width` stays in logical pixels whatever the grid scale.
    pub fn stroke_path_scaled(&mut self, path: &sk::Path, at: Point, k: f32, width: f32, c: Color) {
        if c.a == 0 || width <= 0.0 || k <= 0.0 {
            return;
        }
        let ts = self.ts().pre_translate(at.x, at.y).pre_scale(k, k);
        let Some(pm) = self.pm.as_mut() else { return };
        let stroke = sk::Stroke {
            width: width / k,
            line_cap: sk::LineCap::Round,
            line_join: sk::LineJoin::Round,
            ..Default::default()
        };
        pm.stroke_path(path, &Self::paint(c), &stroke, ts, None);
    }

    /// Stroke part of a circle, with round ends. Angles are in turns,
    /// clockwise from twelve o'clock: `stroke_arc(c, r, 0.0, 0.25, ..)` is
    /// the top-right quarter.
    pub fn stroke_arc(
        &mut self,
        center: Point,
        radius: f32,
        start: f32,
        sweep: f32,
        width: f32,
        c: Color,
    ) {
        if sweep <= 0.0 || radius <= 0.0 {
            return;
        }
        let tau = std::f32::consts::TAU;
        let sweep = sweep.min(1.0);
        // One cubic per quarter turn or less is visually exact.
        let segments = (sweep * 4.0).ceil().max(1.0) as usize;
        let step = sweep * tau / segments as f32;
        let k = 4.0 / 3.0 * (step / 4.0).tan();
        let point = |a: f32| (center.x + radius * a.sin(), center.y - radius * a.cos());
        let tangent = |a: f32| (radius * a.cos(), radius * a.sin());
        let mut pb = sk::PathBuilder::new();
        let mut a = start * tau;
        let (x, y) = point(a);
        pb.move_to(x, y);
        for _ in 0..segments {
            let b = a + step;
            let (p0, t0) = (point(a), tangent(a));
            let (p1, t1) = (point(b), tangent(b));
            pb.cubic_to(
                p0.0 + k * t0.0,
                p0.1 + k * t0.1,
                p1.0 - k * t1.0,
                p1.1 - k * t1.1,
                p1.0,
                p1.1,
            );
            a = b;
        }
        if let Some(path) = pb.finish() {
            self.stroke_path(&path, width, c);
        }
    }

    pub fn line(&mut self, a: Point, b: Point, width: f32, c: Color) {
        let mut pb = sk::PathBuilder::new();
        pb.move_to(a.x, a.y);
        pb.line_to(b.x, b.y);
        if let Some(path) = pb.finish() {
            self.stroke_path(&path, width, c);
        }
    }

    /// Rounded rectangle filled with a top-to-bottom gradient.
    pub fn fill_rrect_vgradient(&mut self, r: Rect, radius: f32, top: Color, bottom: Color) {
        let ts = self.ts();
        let Some(pm) = self.pm.as_mut() else { return };
        let Some(path) = rrect_path(r, [radius; 4]) else {
            return;
        };
        let shader = sk::LinearGradient::new(
            sk::Point::from_xy(r.x, r.y),
            sk::Point::from_xy(r.x, r.bottom()),
            vec![
                sk::GradientStop::new(0.0, top.sk()),
                sk::GradientStop::new(1.0, bottom.sk()),
            ],
            sk::SpreadMode::Pad,
            sk::Transform::identity(),
        );
        let Some(shader) = shader else { return };
        let paint = sk::Paint {
            shader,
            anti_alias: true,
            ..Default::default()
        };
        pm.fill_path(&path, &paint, sk::FillRule::Winding, ts, None);
    }

    /// Soft drop shadow for a rounded rectangle.
    ///
    /// Computed analytically from the shape's signed distance field instead
    /// of blurring a mask: `blur` is the CSS-style blur radius (2σ) and `dy`
    /// the vertical offset. Only the band around the edge is touched; the
    /// interior is left for the shape itself to cover.
    pub fn shadow(&mut self, r: Rect, radius: f32, blur: f32, dy: f32, c: Color) {
        if c.a == 0 || blur <= 0.0 {
            return;
        }
        let scale = self.scale;
        let (ox, oy) = (self.origin.x, self.origin.y);
        let (bw, bh) = (self.width as i32, self.height as i32);
        let Some(pm) = self.pm.as_mut() else { return };

        // Everything below is in device pixels.
        let sigma = (blur * scale / 2.0).max(0.5);
        let reach = sigma * 3.0;
        let cx = (r.cx() + ox) * scale;
        let cy = (r.cy() + oy + dy) * scale;
        let hw = r.w * scale / 2.0;
        let hh = r.h * scale / 2.0;
        let rad = (radius * scale).min(hw).min(hh);

        let x0 = ((cx - hw - reach).floor() as i32).max(0);
        let x1 = ((cx + hw + reach).ceil() as i32).min(bw);
        let y0 = ((cy - hh - reach).floor() as i32).max(0);
        let y1 = ((cy + hh + reach).ceil() as i32).min(bh);
        if x0 >= x1 || y0 >= y1 {
            return;
        }

        // Gaussian falloff by distance, tabulated over [-reach, reach].
        const N: usize = 256;
        let mut lut = [0u8; N];
        for (i, v) in lut.iter_mut().enumerate() {
            let d = (i as f32 / (N - 1) as f32) * 2.0 * reach - reach;
            let cov = 0.5 * erfc(d / (sigma * std::f32::consts::SQRT_2));
            *v = (cov * c.a as f32).round().clamp(0.0, 255.0) as u8;
        }
        let k = (N - 1) as f32 / (2.0 * reach);
        // Skip pixels far enough inside that the shape fully covers them.
        let skip_inside = -(reach.min(rad.max(2.0)) + 1.0);

        let stride = bw as usize * 4;
        let data = pm.data_mut();
        let (cr, cg, cb) = (c.r as u32, c.g as u32, c.b as u32);
        let skip = -skip_inside;
        for y in y0..y1 {
            let dyc = (y as f32 + 0.5 - cy).abs();
            let py = dyc - (hh - rad);
            let row = &mut data[y as usize * stride..(y as usize + 1) * stride];
            // On rows well inside the shape, the middle span is covered by
            // the shape itself: visit only the two edge bands.
            let (gap_l, gap_r) = if dyc < hh - skip && hw > skip {
                (
                    ((cx - (hw - skip)).ceil() as i32).clamp(x0, x1),
                    ((cx + (hw - skip)).floor() as i32).clamp(x0, x1),
                )
            } else {
                (x1, x1)
            };
            for (from, to) in [(x0, gap_l), (gap_r, x1)] {
                for x in from..to {
                    let px = (x as f32 + 0.5 - cx).abs() - (hw - rad);
                    let d = if px > 0.0 && py > 0.0 {
                        (px * px + py * py).sqrt() - rad
                    } else {
                        px.max(py) - rad
                    };
                    if d < skip_inside || d >= reach {
                        continue;
                    }
                    let a = lut[((d + reach) * k) as usize] as u32;
                    if a == 0 {
                        continue;
                    }
                    let inv = 255 - a;
                    let o = x as usize * 4;
                    row[o] = div255(cb * a + row[o] as u32 * inv);
                    row[o + 1] = div255(cg * a + row[o + 1] as u32 * inv);
                    row[o + 2] = div255(cr * a + row[o + 2] as u32 * inv);
                    row[o + 3] = div255(255 * a + row[o + 3] as u32 * inv);
                }
            }
        }
    }

    /// Copy an opaque device-resolution BGRx image so that its top-left
    /// lands on logical point `at` (rounded to the device grid).
    pub fn blit(&mut self, src: &[u8], sw: u32, sh: u32, at: Point) {
        let (fx, fy) = self.dev(at);
        let (dx, dy) = (fx.round() as i32, fy.round() as i32);
        let clip = self.clip;
        let bw = self.width as usize;
        let Some(pm) = self.pm.as_mut() else { return };
        if src.len() < (sw as usize) * (sh as usize) * 4 {
            return;
        }
        let x0 = dx.max(clip.x0);
        let x1 = (dx + sw as i32).min(clip.x1);
        let y0 = dy.max(clip.y0);
        let y1 = (dy + sh as i32).min(clip.y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let n = (x1 - x0) as usize * 4;
        let data = pm.data_mut();
        for y in y0..y1 {
            let s = ((y - dy) as usize * sw as usize + (x0 - dx) as usize) * 4;
            let d = (y as usize * bw + x0 as usize) * 4;
            data[d..d + n].copy_from_slice(&src[s..s + n]);
        }
    }

    /// Paint the four corner notches of `r` with `bg`, turning whatever was
    /// blitted there into a rounded rectangle on a flat background.
    pub fn round_corners(&mut self, r: Rect, radius: f32, bg: Color) {
        if radius <= 0.0 {
            return;
        }
        let k = radius * (1.0 - KAPPA);
        let mut pb = sk::PathBuilder::new();
        // Each notch: corner point → along one edge → arc back to the other.
        let corners = [
            (r.x, r.y, 1.0, 1.0),
            (r.right(), r.y, -1.0, 1.0),
            (r.right(), r.bottom(), -1.0, -1.0),
            (r.x, r.bottom(), 1.0, -1.0),
        ];
        for (x, y, sx, sy) in corners {
            pb.move_to(x, y);
            pb.line_to(x + sx * radius, y);
            pb.cubic_to(x + sx * k, y, x, y + sy * k, x, y + sy * radius);
            pb.close();
        }
        if let Some(path) = pb.finish() {
            self.fill_path(&path, bg);
        }
    }

    /// Blend an 8-bit coverage mask in `color` with its top-left at device
    /// pixel (`dx`, `dy`). This is the text path.
    pub(crate) fn blend_mask(
        &mut self,
        mask: &[u8],
        mw: u32,
        mh: u32,
        dx: i32,
        dy: i32,
        color: Color,
    ) {
        let clip = self.clip;
        let bw = self.width as usize;
        let Some(pm) = self.pm.as_mut() else { return };
        let x0 = dx.max(clip.x0);
        let x1 = (dx + mw as i32).min(clip.x1);
        let y0 = dy.max(clip.y0);
        let y1 = (dy + mh as i32).min(clip.y1);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let (cr, cg, cb, ca) = (
            color.r as u32,
            color.g as u32,
            color.b as u32,
            color.a as u32,
        );
        let data = pm.data_mut();
        for y in y0..y1 {
            let mrow = (y - dy) as usize * mw as usize;
            let drow = y as usize * bw * 4;
            for x in x0..x1 {
                let cov = mask[mrow + (x - dx) as usize] as u32;
                if cov == 0 {
                    continue;
                }
                let a = div255(cov * ca) as u32;
                let inv = 255 - a;
                let o = drow + x as usize * 4;
                data[o] = div255(cb * a + data[o] as u32 * inv);
                data[o + 1] = div255(cg * a + data[o + 1] as u32 * inv);
                data[o + 2] = div255(cr * a + data[o + 2] as u32 * inv);
                data[o + 3] = div255(255 * a + data[o + 3] as u32 * inv);
            }
        }
    }
}

/// Bézier circle constant.
const KAPPA: f32 = 0.552_284_8;

/// Rounded-rectangle path. Radii order: TL, TR, BR, BL.
pub fn rrect_path(r: Rect, radii: [f32; 4]) -> Option<sk::Path> {
    if r.is_empty() {
        return None;
    }
    let max_r = r.w.min(r.h) / 2.0;
    let [tl, tr, br, bl] = radii.map(|v| v.clamp(0.0, max_r));
    let (l, t, rt, b) = (r.x, r.y, r.right(), r.bottom());
    let mut pb = sk::PathBuilder::new();
    pb.move_to(l + tl, t);
    pb.line_to(rt - tr, t);
    if tr > 0.0 {
        let k = tr * (1.0 - KAPPA);
        pb.cubic_to(rt - k, t, rt, t + k, rt, t + tr);
    }
    pb.line_to(rt, b - br);
    if br > 0.0 {
        let k = br * (1.0 - KAPPA);
        pb.cubic_to(rt, b - k, rt - k, b, rt - br, b);
    }
    pb.line_to(l + bl, b);
    if bl > 0.0 {
        let k = bl * (1.0 - KAPPA);
        pb.cubic_to(l + k, b, l, b - k, l, b - bl);
    }
    pb.line_to(l, t + tl);
    if tl > 0.0 {
        let k = tl * (1.0 - KAPPA);
        pb.cubic_to(l, t + k, l + k, t, l + tl, t);
    }
    pb.close();
    pb.finish()
}

/// Exact `x / 255` with rounding for `x` in `0..=65025`.
#[inline(always)]
fn div255(x: u32) -> u8 {
    let x = x + 128;
    ((x + (x >> 8)) >> 8) as u8
}

/// Complementary error function (Abramowitz–Stegun 7.1.26, |err| < 1.5e-7).
fn erfc(x: f32) -> f32 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * z);
    let poly = t
        * (0.254_829_6
            + t * (-0.284_496_74 + t * (1.421_413_7 + t * (-1.453_152 + t * 1.061_405_4))));
    let e = poly * (-z * z).exp();
    if x >= 0.0 { e } else { 2.0 - e }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gfx::rect;

    #[test]
    fn div255_is_exact() {
        for x in 0..=65025u32 {
            assert_eq!(div255(x) as u32, (x + 127) / 255, "x = {x}");
        }
    }

    #[test]
    fn colours_land_in_bgra_order() {
        let mut buf = vec![0u8; 4 * 4 * 4];
        let mut c = Canvas::new(&mut buf, 4, 4, 1.0);
        c.fill_rect(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 4.0,
                h: 4.0,
            },
            Color::rgba(10, 20, 30, 255),
        );
        assert_eq!(&buf[0..4], &[30, 20, 10, 255]);
    }

    #[test]
    fn arcs_start_at_twelve_and_run_clockwise() {
        let (w, h) = (64u32, 64u32);
        let mut buf = vec![0u8; (w * h * 4) as usize];
        let mut c = Canvas::new(&mut buf, w, h, 1.0);
        c.stroke_arc(pt(32.0, 32.0), 20.0, 0.0, 0.25, 4.0, Color::WHITE);
        let lit = |x: u32, y: u32| buf[((y * w + x) * 4 + 3) as usize] > 128;
        assert!(lit(32, 12), "top of the circle");
        assert!(lit(52, 32), "three o'clock");
        assert!(lit(46, 18), "between them, on the circle");
        assert!(!lit(32, 52), "six o'clock is beyond a quarter turn");
        assert!(!lit(12, 32), "nine o'clock");
        assert!(!lit(32, 32), "the centre is not stroked");
    }

    #[test]
    fn pixels_copied_out_go_back_exactly() {
        let (w, h) = (16u32, 12u32);
        let mut buf: Vec<u8> = (0..w * h * 4).map(|i| i as u8).collect();
        let original = buf.clone();
        let mut c = Canvas::new(&mut buf, w, h, 2.0);
        let area = c.device_rect(rect(2.0, 1.0, 3.0, 2.0));
        assert_eq!(area, [4, 2, 10, 6]);
        let mut kept = Vec::new();
        assert!(c.copy_out(area, &mut kept));
        assert_eq!(kept.len(), 6 * 4 * 4);
        c.fill_rect(rect(0.0, 0.0, 8.0, 6.0), Color::WHITE);
        assert!(c.copy_in(area, &kept));
        // A mismatched size is refused.
        assert!(!c.copy_in([0, 0, 3, 3], &kept));
        for y in 2..6usize {
            let row = y * w as usize * 4;
            assert_eq!(&buf[row + 16..row + 40], &original[row + 16..row + 40]);
        }
        assert_eq!(buf[0], 255);
        // Rectangles are clamped to the buffer.
        let c = Canvas::new(&mut buf, w, h, 2.0);
        assert_eq!(
            c.device_rect(rect(-5.0, -5.0, 100.0, 100.0)),
            [0, 0, 16, 12]
        );
    }

    #[test]
    fn null_canvas_ignores_everything() {
        let mut c = Canvas::null(1.0);
        c.clear(Color::WHITE);
        c.fill_rrect(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            3.0,
            Color::WHITE,
        );
        c.shadow(
            Rect {
                x: 0.0,
                y: 0.0,
                w: 10.0,
                h: 10.0,
            },
            3.0,
            8.0,
            2.0,
            Color::BLACK,
        );
        assert!(c.is_null());
    }
}
