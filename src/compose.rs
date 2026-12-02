//! The compositor: source frame + [`Edit`] → finished pixels.
//!
//! One code path renders both the editor's preview and every export, so what
//! is shown is what is saved. The pipeline per frame is:
//!
//! 1. crop the source and scale it to its place in the output;
//! 2. hide the redaction zones (in output space, so cost follows the zone's
//!    size on screen);
//! 3. lay it over the *plate* — background plus drop shadow, rendered once
//!    per layout — with anti-aliased rounded corners.
//!
//! Everything static lives in the plate, so a frame costs one copy of the
//! plate's border, one scaled copy of the recording, and the zones.

use crate::backgrounds;
use crate::edit::{Edit, FrameStyle, PxRect, ZoneStyle};
use crate::gfx::image::Scaler;
use crate::gfx::{Canvas, Color, rect};

/// Padding at the top of the slider, as a fraction of the content's
/// shorter side.
const MAX_PADDING: f64 = 0.16;
/// Corner radius at the top of the slider, same unit.
const MAX_RADIUS: f64 = 0.07;
/// Fill for [`ZoneStyle::Solid`] (B, G, R).
const SOLID_FILL: [u8; 3] = [0x20, 0x1C, 0x1B];

/// How big the output should be.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    /// Output pixels per source pixel (export; at most 1).
    Scale(f64),
    /// Largest size that fits a box, never enlarging (preview).
    Fit { max_w: u32, max_h: u32 },
}

/// Where everything goes in the output.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    /// Output size in pixels.
    pub out: (u32, u32),
    /// The recording's rectangle inside the output: x, y, w, h.
    pub inner: (u32, u32, u32, u32),
    /// Output pixels per source pixel.
    pub scale: f64,
    /// Corner radius of the recording, output pixels.
    pub radius: f32,
    /// The part of the source that is shown.
    pub visible: PxRect,
}

impl Layout {
    /// Map a source-pixel rectangle to output pixels (may fall outside
    /// `inner` if the rectangle is partly cropped away).
    pub fn to_output(&self, r: PxRect) -> (f64, f64, f64, f64) {
        (
            self.inner.0 as f64 + (r.x as f64 - self.visible.x as f64) * self.scale,
            self.inner.1 as f64 + (r.y as f64 - self.visible.y as f64) * self.scale,
            r.w as f64 * self.scale,
            r.h as f64 * self.scale,
        )
    }
}

/// Work out the output geometry for `edit` applied to a `source`-sized
/// recording. `even` rounds the output up to even dimensions, which video
/// encoders require.
pub fn layout(source: (u32, u32), edit: &Edit, target: Target, even: bool) -> Layout {
    let visible = edit.visible(source);
    let (cw, ch) = (visible.w.max(1) as f64, visible.h.max(1) as f64);
    let plain = edit.frame.is_plain();

    // The canvas, still in source pixels.
    let (mut canvas_w, mut canvas_h) = (cw, ch);
    if !plain {
        let pad = (edit.frame.padding as f64 * MAX_PADDING * cw.min(ch)).round();
        canvas_w += 2.0 * pad;
        canvas_h += 2.0 * pad;
        if let Some(ratio) = edit.frame.aspect.ratio() {
            // Grow whichever side is short of the requested shape.
            if canvas_w / canvas_h < ratio {
                canvas_w = (canvas_h * ratio).round();
            } else {
                canvas_h = (canvas_w / ratio).round();
            }
        }
    }

    let scale = match target {
        Target::Scale(k) => k.clamp(0.01, 1.0),
        Target::Fit { max_w, max_h } => (max_w as f64 / canvas_w)
            .min(max_h as f64 / canvas_h)
            .min(1.0),
    };
    let mut out_w = ((canvas_w * scale).round() as u32).max(1);
    let mut out_h = ((canvas_h * scale).round() as u32).max(1);
    let mut inner_w = ((cw * scale).round() as u32).clamp(1, out_w);
    let mut inner_h = ((ch * scale).round() as u32).clamp(1, out_h);
    if even {
        if plain {
            // No background to pad with: give up at most one pixel.
            inner_w = (inner_w & !1).max(2);
            inner_h = (inner_h & !1).max(2);
            out_w = inner_w;
            out_h = inner_h;
        } else {
            out_w += out_w & 1;
            out_h += out_h & 1;
        }
    }
    let inner = (
        (out_w - inner_w) / 2,
        (out_h - inner_h) / 2,
        inner_w,
        inner_h,
    );
    // At full scale, an odd-sized plain recording loses its last row or
    // column outright instead of being resampled by a fraction of a pixel.
    let mut visible = visible;
    if plain && even && scale == 1.0 {
        visible.w = visible.w.min(inner_w);
        visible.h = visible.h.min(inner_h);
    }
    let radius = if plain {
        0.0
    } else {
        (edit.frame.radius as f64 * MAX_RADIUS * cw.min(ch) * scale) as f32
    };
    Layout {
        out: (out_w, out_h),
        inner,
        scale,
        radius,
        visible,
    }
}

pub struct Composer {
    layout: Layout,
    source: (u32, u32),
    frame: FrameStyle,
    /// Background and shadow, `out`-sized. Empty in plain mode.
    plate: Vec<u8>,
    /// Coverage of the top-left corner's quarter circle, `r` x `r`.
    corner: Vec<u8>,
    corner_size: usize,
    zones: Vec<(usize, usize, usize, usize, ZoneStyle, usize)>,
    scaler: Scaler,
    grid: Vec<[u32; 3]>,
    grid_smooth: Vec<[u32; 3]>,
}

impl Composer {
    pub fn new(source: (u32, u32), edit: &Edit, target: Target, even: bool) -> Composer {
        let mut composer = Composer {
            layout: Layout {
                out: (0, 0),
                inner: (0, 0, 0, 0),
                scale: 0.0,
                radius: 0.0,
                visible: PxRect::default(),
            },
            source,
            frame: edit.frame,
            plate: Vec::new(),
            corner: Vec::new(),
            corner_size: 0,
            zones: Vec::new(),
            scaler: Scaler::new(),
            grid: Vec::new(),
            grid_smooth: Vec::new(),
        };
        composer.set_edit(edit, target, even);
        composer
    }

    /// Switch to a different edit or output size, redoing only what
    /// changed. Dragging a redaction around leaves the layout alone, so
    /// the plate (the expensive part) is kept; moving a slider rebuilds it.
    pub fn set_edit(&mut self, edit: &Edit, target: Target, even: bool) {
        let layout = layout(self.source, edit, target, even);
        if layout != self.layout || edit.frame != self.frame {
            self.layout = layout;
            self.frame = edit.frame;
            self.build_plate();
        }
        self.place_zones(edit);
    }

    fn build_plate(&mut self) {
        let layout = self.layout;
        let (ow, oh) = layout.out;
        let (ix, iy, iw, ih) = layout.inner;
        self.plate.clear();
        if !self.frame.is_plain() {
            self.plate = backgrounds::render(self.frame.background, ow, oh);
            let strength = self.frame.shadow.clamp(0.0, 1.0);
            if strength > 0.0 {
                // A wide soft shadow plus a tight one, both scaled to the
                // recording so they read the same at any output size.
                let unit = (iw.min(ih) as f32 * 0.035).max(2.0);
                let r = rect(ix as f32, iy as f32, iw as f32, ih as f32);
                let mut canvas = Canvas::new(&mut self.plate, ow, oh, 1.0);
                canvas.shadow(
                    r,
                    layout.radius,
                    unit * 2.2,
                    unit * 0.7,
                    Color::rgba(0, 0, 0, (strength * 120.0) as u8),
                );
                canvas.shadow(
                    r,
                    layout.radius,
                    unit * 0.5,
                    unit * 0.15,
                    Color::rgba(0, 0, 0, (strength * 70.0) as u8),
                );
            }
        }

        // Quarter-circle coverage for the rounded corners.
        let size = (layout.radius.ceil() as usize)
            .min(iw as usize / 2)
            .min(ih as usize / 2);
        self.corner_size = size;
        self.corner.clear();
        self.corner.resize(size * size, 255);
        let r = layout.radius.min(size as f32);
        for y in 0..size {
            for x in 0..size {
                let (dx, dy) = (r - x as f32 - 0.5, r - y as f32 - 0.5);
                let inside = r - (dx * dx + dy * dy).sqrt() + 0.5;
                self.corner[y * size + x] = (inside.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
    }

    /// Zones in content coordinates, clipped to what is visible.
    fn place_zones(&mut self, edit: &Edit) {
        let layout = self.layout;
        let (iw, ih) = (layout.inner.2 as usize, layout.inner.3 as usize);
        let s = layout.scale;
        self.zones.clear();
        for zone in &edit.zones {
            let Some(shown) = zone.rect.intersect(&layout.visible) else {
                continue;
            };
            let x0 = (((shown.x - layout.visible.x) as f64 * s).floor() as usize).min(iw);
            let y0 = (((shown.y - layout.visible.y) as f64 * s).floor() as usize).min(ih);
            let x1 = (((shown.right() - layout.visible.x) as f64 * s).ceil() as usize).min(iw);
            let y1 = (((shown.bottom() - layout.visible.y) as f64 * s).ceil() as usize).min(ih);
            if x1 <= x0 || y1 <= y0 {
                continue;
            }
            // Cell size follows the zone's size in the *source*, so the
            // result looks the same in the preview and at full size.
            let short = zone.rect.w.min(zone.rect.h) as f64;
            let cell_source = match zone.style {
                ZoneStyle::Blur => (short / 5.0).clamp(12.0, 40.0),
                ZoneStyle::Pixelate => (short / 9.0).clamp(8.0, 28.0),
                ZoneStyle::Solid => 1.0,
            };
            let cell = ((cell_source * s).round() as usize).max(2);
            self.zones.push((x0, y0, x1, y1, zone.style, cell));
        }
    }

    pub fn layout(&self) -> &Layout {
        &self.layout
    }

    /// Compose one frame. `frame` is the full source frame (BGRx); `out`
    /// becomes `layout().out`-sized opaque BGRx.
    ///
    /// Everything is written straight into `out`, each pixel once where
    /// possible: at 4K a frame is 33 MB, and copies are what this costs.
    pub fn render(&mut self, frame: &[u8], out: &mut Vec<u8>) {
        let (sw, sh) = self.source;
        let (ow, oh) = (self.layout.out.0 as usize, self.layout.out.1 as usize);
        let (ix, iy, iw, ih) = self.layout.inner;
        out.resize(ow * oh * 4, 255);
        if frame.len() < sw as usize * sh as usize * 4 {
            out.fill(0);
            return;
        }
        let plain = self.frame.is_plain();
        let stride = ow * 4;
        let (left, right) = (ix as usize * 4, (ix + iw) as usize * 4);

        // 1. The plate, around where the recording goes.
        if !plain {
            for (y, (row, plate)) in out
                .chunks_exact_mut(stride)
                .zip(self.plate.chunks_exact(stride))
                .enumerate()
            {
                if y < iy as usize || y >= (iy + ih) as usize {
                    row.copy_from_slice(plate);
                } else {
                    row[..left].copy_from_slice(&plate[..left]);
                    row[right..].copy_from_slice(&plate[right..]);
                }
            }
        }

        // 2. The recording, cropped and scaled into place in one go.
        let v = self.layout.visible;
        let placed = self.scaler.downscale_into(
            frame,
            sw,
            sh,
            (v.x, v.y, v.w, v.h),
            out,
            ow as u32,
            oh as u32,
            (ix, iy, iw, ih),
        );
        if !placed {
            out.fill(0);
            return;
        }

        // 3. Redactions, in place.
        let zones = std::mem::take(&mut self.zones);
        let (ox, oy) = (ix as usize, iy as usize);
        for &(x0, y0, x1, y1, style, cell) in &zones {
            self.hide(out, ow, ox + x0, oy + y0, ox + x1, oy + y1, style, cell);
        }
        self.zones = zones;

        // 4. Rounded corners: let the plate back through where the
        // quarter-circle mask says so.
        let r = self.corner_size;
        if !plain && r > 0 {
            let (iw, ih) = (iw as usize, ih as usize);
            for y in 0..r {
                for x in 0..r {
                    let cover = self.corner[y * r + x] as u32;
                    if cover == 255 {
                        continue;
                    }
                    for (px, py) in [
                        (x, y),
                        (iw - 1 - x, y),
                        (x, ih - 1 - y),
                        (iw - 1 - x, ih - 1 - y),
                    ] {
                        let at = ((oy + py) * ow + ox + px) * 4;
                        for k in 0..3 {
                            let (top, under) = (out[at + k] as u32, self.plate[at + k] as u32);
                            out[at + k] = ((top * cover + under * (255 - cover) + 127) / 255) as u8;
                        }
                    }
                }
            }
        }
    }

    /// Hide one zone of `buf` (a `bw`-wide BGRx image) in place.
    #[allow(clippy::too_many_arguments)]
    fn hide(
        &mut self,
        buf: &mut [u8],
        bw: usize,
        x0: usize,
        y0: usize,
        x1: usize,
        y1: usize,
        style: ZoneStyle,
        cell: usize,
    ) {
        let (w, h) = (x1 - x0, y1 - y0);
        if style == ZoneStyle::Solid {
            for y in y0..y1 {
                for px in buf[(y * bw + x0) * 4..(y * bw + x1) * 4].chunks_exact_mut(4) {
                    px[..3].copy_from_slice(&SOLID_FILL);
                }
            }
            return;
        }

        // Average the zone into a grid of cells. This is the step that
        // destroys the detail: nothing finer than a cell survives it.
        let (gw, gh) = (w.div_ceil(cell), h.div_ceil(cell));
        self.grid.clear();
        self.grid.resize(gw * gh, [0; 3]);
        let mut counts = vec![0u32; gw * gh];
        for y in 0..h {
            let gy = y / cell;
            let row = &buf[((y0 + y) * bw + x0) * 4..((y0 + y) * bw + x1) * 4];
            for (x, px) in row.chunks_exact(4).enumerate() {
                let g = &mut self.grid[gy * gw + x / cell];
                g[0] += px[0] as u32;
                g[1] += px[1] as u32;
                g[2] += px[2] as u32;
                counts[gy * gw + x / cell] += 1;
            }
        }
        for (g, n) in self.grid.iter_mut().zip(&counts) {
            let n = (*n).max(1);
            *g = [g[0] / n, g[1] / n, g[2] / n];
        }

        if style == ZoneStyle::Pixelate {
            for y in 0..h {
                let gy = y / cell;
                let row = &mut buf[((y0 + y) * bw + x0) * 4..((y0 + y) * bw + x1) * 4];
                for (x, px) in row.chunks_exact_mut(4).enumerate() {
                    let g = self.grid[gy * gw + x / cell];
                    px[0] = g[0] as u8;
                    px[1] = g[1] as u8;
                    px[2] = g[2] as u8;
                }
            }
            return;
        }

        // Blur: soften the grid itself, then interpolate between cell
        // centres so no cell edges show.
        self.grid_smooth.clear();
        self.grid_smooth.resize(gw * gh, [0; 3]);
        for gy in 0..gh {
            for gx in 0..gw {
                let mut acc = [0u32; 3];
                let mut n = 0;
                for yy in gy.saturating_sub(1)..(gy + 2).min(gh) {
                    for xx in gx.saturating_sub(1)..(gx + 2).min(gw) {
                        let g = self.grid[yy * gw + xx];
                        acc = [acc[0] + g[0], acc[1] + g[1], acc[2] + g[2]];
                        n += 1;
                    }
                }
                self.grid_smooth[gy * gw + gx] = [acc[0] / n, acc[1] / n, acc[2] / n];
            }
        }
        let grid = &self.grid_smooth;
        let inv = 1.0 / cell as f32;
        for y in 0..h {
            let fy = ((y as f32 + 0.5) * inv - 0.5).clamp(0.0, (gh - 1) as f32);
            let gy0 = fy as usize;
            let gy1 = (gy0 + 1).min(gh - 1);
            let ty = ((fy - gy0 as f32) * 256.0) as u32;
            let row = &mut buf[((y0 + y) * bw + x0) * 4..((y0 + y) * bw + x1) * 4];
            for (x, px) in row.chunks_exact_mut(4).enumerate() {
                let fx = ((x as f32 + 0.5) * inv - 0.5).clamp(0.0, (gw - 1) as f32);
                let gx0 = fx as usize;
                let gx1 = (gx0 + 1).min(gw - 1);
                let tx = ((fx - gx0 as f32) * 256.0) as u32;
                let (a, b) = (grid[gy0 * gw + gx0], grid[gy0 * gw + gx1]);
                let (c, d) = (grid[gy1 * gw + gx0], grid[gy1 * gw + gx1]);
                for k in 0..3 {
                    let top = a[k] * (256 - tx) + b[k] * tx;
                    let bottom = c[k] * (256 - tx) + d[k] * tx;
                    px[k] = ((top * (256 - ty) + bottom * ty + (1 << 15)) >> 16) as u8;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::{Aspect, Zone};

    fn plain() -> FrameStyle {
        FrameStyle {
            background: 0,
            ..FrameStyle::default()
        }
    }

    fn framed() -> FrameStyle {
        FrameStyle {
            background: 1,
            padding: 0.5,
            radius: 0.5,
            shadow: 0.5,
            aspect: Aspect::Auto,
        }
    }

    /// A frame whose pixel values encode their own position.
    fn source(w: u32, h: u32) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                v.extend_from_slice(&[
                    (x % 251) as u8,
                    (y % 241) as u8,
                    ((x + y) % 239) as u8,
                    255,
                ]);
            }
        }
        v
    }

    #[test]
    fn plain_edit_at_full_scale_is_the_source_unchanged() {
        let (w, h) = (64, 40);
        let edit = Edit::new(1.0, plain());
        let mut c = Composer::new((w, h), &edit, Target::Scale(1.0), false);
        let src = source(w, h);
        let mut out = Vec::new();
        c.render(&src, &mut out);
        assert_eq!(c.layout().out, (w, h));
        assert_eq!(out, src);
    }

    #[test]
    fn crop_keeps_exactly_the_cropped_pixels() {
        let (w, h) = (64, 40);
        let mut edit = Edit::new(1.0, plain());
        edit.crop = Some(PxRect::new(10, 5, 20, 12));
        let mut c = Composer::new((w, h), &edit, Target::Scale(1.0), false);
        let src = source(w, h);
        let mut out = Vec::new();
        c.render(&src, &mut out);
        assert_eq!(c.layout().out, (20, 12));
        assert_eq!(
            &out[..4],
            &src[((5 * 64 + 10) * 4) as usize..((5 * 64 + 10) * 4 + 4) as usize]
        );
    }

    #[test]
    fn frame_adds_padding_and_respects_aspect() {
        let edit = Edit::new(1.0, framed());
        let l = layout((1000, 500), &edit, Target::Scale(1.0), false);
        let pad = (0.5 * MAX_PADDING * 500.0).round() as u32;
        assert_eq!(l.out, (1000 + 2 * pad, 500 + 2 * pad));
        assert_eq!(l.inner, (pad, pad, 1000, 500));
        assert!(l.radius > 0.0);

        let mut square = edit.clone();
        square.frame.aspect = Aspect::Square;
        let l = layout((1000, 500), &square, Target::Scale(1.0), false);
        assert_eq!(l.out.0, l.out.1);
        // Content stays centred.
        assert_eq!(l.inner.0 * 2 + l.inner.2, l.out.0);
        assert!((l.inner.1 * 2 + l.inner.3).abs_diff(l.out.1) <= 1);
    }

    #[test]
    fn fit_target_never_enlarges_and_video_sizes_are_even() {
        let edit = Edit::new(1.0, plain());
        let l = layout(
            (300, 200),
            &edit,
            Target::Fit {
                max_w: 2000,
                max_h: 2000,
            },
            false,
        );
        assert_eq!(l.out, (300, 200));
        let l = layout((1921, 1081), &edit, Target::Scale(0.5), true);
        assert_eq!((l.out.0 % 2, l.out.1 % 2), (0, 0));
        let l = layout(
            (1001, 501),
            &Edit::new(1.0, framed()),
            Target::Scale(1.0),
            true,
        );
        assert_eq!((l.out.0 % 2, l.out.1 % 2), (0, 0));
        assert!(l.inner.0 + l.inner.2 <= l.out.0 && l.inner.1 + l.inner.3 <= l.out.1);
    }

    #[test]
    fn corners_show_the_background_and_the_middle_shows_the_recording() {
        let (w, h) = (200, 120);
        let edit = Edit::new(1.0, framed());
        let mut c = Composer::new((w, h), &edit, Target::Scale(1.0), false);
        let src = vec![255u8; (w * h * 4) as usize]; // white recording
        let mut out = Vec::new();
        c.render(&src, &mut out);
        let l = *c.layout();
        let at = |x: u32, y: u32| {
            let o = ((y * l.out.0 + x) * 4) as usize;
            [out[o], out[o + 1], out[o + 2]]
        };
        let (ix, iy, iw, ih) = l.inner;
        assert_eq!(at(ix + iw / 2, iy + ih / 2), [255, 255, 255]);
        // The very corner pixel of the recording's box is background.
        assert_ne!(at(ix, iy), [255, 255, 255]);
        assert_ne!(at(ix + iw - 1, iy + ih - 1), [255, 255, 255]);
        // Just outside the box: background, darkened by the shadow or not.
        assert_ne!(at(ix - 1, iy + ih / 2), [255, 255, 255]);
    }

    #[test]
    fn zones_destroy_detail_inside_and_touch_nothing_outside() {
        let (w, h) = (240u32, 160u32);
        // One-pixel stripes: the finest detail there is.
        let mut src = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                let v = if x % 2 == 0 { 255 } else { 0 };
                src.extend_from_slice(&[v, v, v, 255]);
            }
        }
        for style in ZoneStyle::ALL {
            let mut edit = Edit::new(1.0, plain());
            edit.zones.push(Zone {
                rect: PxRect::new(60, 40, 100, 60),
                style,
            });
            let mut c = Composer::new((w, h), &edit, Target::Scale(1.0), false);
            let mut out = Vec::new();
            c.render(&src, &mut out);
            let px = |x: u32, y: u32| out[((y * w + x) * 4) as usize] as i32;
            // Inside: neighbours no longer alternate black and white.
            for x in 70..150 {
                assert!(
                    (px(x, 70) - px(x + 1, 70)).abs() < 40,
                    "{style:?}: stripes survive at x={x}"
                );
            }
            // Outside: untouched.
            assert_eq!(px(58, 70), 255);
            assert_eq!(px(59, 70), 0);
            assert_eq!(px(160, 70), 255);
            assert_eq!(px(100, 39), 255);
        }
    }

    #[test]
    fn set_edit_gives_the_same_pixels_as_a_fresh_composer() {
        let (w, h) = (160u32, 100u32);
        let src = source(w, h);
        let target = Target::Fit {
            max_w: 120,
            max_h: 120,
        };
        let mut edit = Edit::new(1.0, framed());
        let mut reused = Composer::new((w, h), &edit, target, false);
        let mut out = Vec::new();
        reused.render(&src, &mut out);
        // A zone appears, then the frame changes, then the crop.
        let steps: [&dyn Fn(&mut Edit); 3] = [
            &|e| {
                e.zones.push(Zone {
                    rect: PxRect::new(20, 20, 60, 40),
                    style: ZoneStyle::Blur,
                })
            },
            &|e| e.frame.padding = 0.9,
            &|e| e.crop = Some(PxRect::new(10, 10, 100, 60)),
        ];
        for step in steps {
            step(&mut edit);
            reused.set_edit(&edit, target, false);
            reused.render(&src, &mut out);
            let mut fresh_out = Vec::new();
            let mut fresh = Composer::new((w, h), &edit, target, false);
            fresh.render(&src, &mut fresh_out);
            assert_eq!(reused.layout(), fresh.layout());
            assert!(
                out == fresh_out,
                "pixels differ after an incremental update"
            );
        }
    }

    #[test]
    fn zones_follow_the_crop_and_scale() {
        let mut edit = Edit::new(1.0, plain());
        edit.crop = Some(PxRect::new(100, 100, 400, 200));
        edit.zones.push(Zone {
            rect: PxRect::new(150, 120, 100, 50),
            style: ZoneStyle::Solid,
        });
        // Entirely cropped away: must simply be ignored.
        edit.zones.push(Zone {
            rect: PxRect::new(0, 0, 50, 50),
            style: ZoneStyle::Solid,
        });
        let mut c = Composer::new((800, 600), &edit, Target::Scale(0.5), false);
        assert_eq!(c.zones.len(), 1);
        assert_eq!(c.layout().out, (200, 100));
        let mut out = Vec::new();
        c.render(&vec![255u8; 800 * 600 * 4], &mut out);
        let px = |x: usize, y: usize| {
            [
                out[(y * 200 + x) * 4],
                out[(y * 200 + x) * 4 + 1],
                out[(y * 200 + x) * 4 + 2],
            ]
        };
        assert_eq!(px(50, 20), SOLID_FILL); // (150-100)/2 .. , (120-100)/2 ..
        assert_eq!(px(20, 20), [255, 255, 255]);
        assert_eq!(px(80, 20), [255, 255, 255]);
    }
}
