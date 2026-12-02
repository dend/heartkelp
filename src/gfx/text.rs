//! Text: one bundled typeface (Inter, variable), shaped with HarfRust and
//! rasterized from skrifa outlines.
//!
//! Why bundle a font: the type ramp in `theme.rs` is tuned to this face's
//! metrics, and what is verified in development is exactly what every user
//! sees. It also means startup does no font discovery at all.
//!
//! Rendering choices, all aimed at crisp small text on ordinary 1x displays:
//! - Inter's optical-size axis follows the rendered size.
//! - The automatic hinter runs in "light" mode with linear metrics kept:
//!   glyphs snap vertically to the pixel grid (sharp baselines, x-heights
//!   and bars) while horizontal shapes and spacing stay untouched.
//! - Baselines sit on whole device pixels; horizontal positions keep
//!   quarter-pixel precision.
//! - Coverage is exact-area (not supersampled) and gets a small contrast
//!   lift for light text, which naive sRGB blending otherwise thins out.

use std::collections::HashMap;
use std::rc::Rc;

use ab_glyph_rasterizer::{Rasterizer, point};
use skrifa::{DrawMemory, Font, GlyphId, HintOptions, PathSink, RasterTarget, ScalerFont, Tag};

use super::canvas::{Canvas, Color};
use super::geom::Point;

static INTER: &[u8] = include_bytes!("../../assets/fonts/Inter.ttf");

/// Horizontal subpixel positions kept per glyph.
const SUBPIXEL_BINS: u32 = 4;
/// Layout cache is dropped wholesale past this many strings (timers and
/// readouts mint new strings continuously).
const MAX_CACHED_LAYOUTS: usize = 768;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Weight {
    Regular = 400,
    Medium = 500,
    Semibold = 600,
    Bold = 700,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    /// Font size in logical pixels.
    pub size: f32,
    pub weight: Weight,
    /// Fixed-width digits, for anything that counts or ticks.
    pub tabular: bool,
}

impl TextStyle {
    pub const fn new(size: f32, weight: Weight) -> TextStyle {
        TextStyle {
            size,
            weight,
            tabular: false,
        }
    }

    pub const fn tabular(mut self) -> TextStyle {
        self.tabular = true;
        self
    }

    pub const fn weight(mut self, weight: Weight) -> TextStyle {
        self.weight = weight;
        self
    }
}

/// How text that does not fit is shortened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Elide {
    /// Keep the beginning: `Long file na…`
    End,
    /// Keep the end, which is the informative part of a path: `…/Pictures/Clips`
    Start,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct FaceKey {
    weight: u16,
    /// Optical size axis value, whole points.
    opsz: u8,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct StyleKey {
    face: FaceKey,
    /// Device pixels per em, 26.6 fixed point.
    ppem_q: u32,
    tabular: bool,
    scale_q: u32,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct GlyphKey {
    face: FaceKey,
    ppem_q: u32,
    glyph: u32,
    bin: u8,
}

struct Face {
    font: Font,
    upem: f32,
    scalers: HashMap<u32, ScalerFont>,
}

struct GlyphBitmap {
    /// Offset from the pen's integer x to the bitmap's left column.
    left: i32,
    /// Rows from the bitmap's top row down to the baseline.
    top: i32,
    w: u32,
    h: u32,
    data: Vec<u8>,
}

/// A shaped, measured run of text ready to draw.
pub struct TextLayout {
    /// Advance width in logical pixels.
    pub width: f32,
    /// Distance from baseline to the top of capital letters (logical px).
    pub cap_height: f32,
    pub ascent: f32,
    pub descent: f32,
    face: FaceKey,
    ppem_q: u32,
    /// (glyph id, x offset in device px, y offset in device px, y up)
    glyphs: Vec<(u32, f32, f32)>,
}

pub struct Fonts {
    base: Font,
    faces: HashMap<FaceKey, Face>,
    glyphs: HashMap<GlyphKey, Option<Rc<GlyphBitmap>>>,
    layouts: HashMap<StyleKey, HashMap<String, Rc<TextLayout>>>,
    layout_count: usize,
    outline: Outline,
    raster: Rasterizer,
    /// Coverage curve applied to light-on-dark text.
    lut_light: [u8; 256],
    hinting: bool,
}

impl Default for Fonts {
    fn default() -> Self {
        Fonts::new()
    }
}

impl Fonts {
    pub fn new() -> Fonts {
        let base = Font::new(INTER, 0).expect("bundled Inter font is valid");
        Fonts {
            base,
            faces: HashMap::new(),
            glyphs: HashMap::new(),
            layouts: HashMap::new(),
            layout_count: 0,
            outline: Outline::default(),
            raster: Rasterizer::new(1, 1),
            lut_light: coverage_lut(1.0 / 1.22),
            hinting: true,
        }
    }

    /// Toggle grid-fitting (on by default). Exposed for visual comparison.
    pub fn set_hinting(&mut self, on: bool) {
        if self.hinting != on {
            self.hinting = on;
            self.faces.clear();
            self.glyphs.clear();
            self.layouts.clear();
            self.layout_count = 0;
        }
    }

    fn style_key(style: TextStyle, scale: f32) -> StyleKey {
        let ppem = style.size * scale;
        StyleKey {
            face: FaceKey {
                weight: style.weight as u16,
                // Inter's optical size axis spans 14..=32.
                opsz: style.size.round().clamp(14.0, 32.0) as u8,
            },
            ppem_q: (ppem * 64.0).round() as u32,
            tabular: style.tabular,
            scale_q: (scale * 120.0).round() as u32,
        }
    }

    fn face(&mut self, key: FaceKey) -> &mut Face {
        let base = &self.base;
        self.faces.entry(key).or_insert_with(|| {
            let font = base
                .instance_builder()
                .variations([("wght", key.weight as f32), ("opsz", key.opsz as f32)])
                .build();
            let upem = font.units_per_em() as f32;
            Face {
                font,
                upem,
                scalers: HashMap::new(),
            }
        })
    }

    fn scaler(&mut self, face: FaceKey, ppem_q: u32) -> &ScalerFont {
        let hinting = self.hinting;
        let f = self.face(face);
        let font = f.font.clone();
        f.scalers.entry(ppem_q).or_insert_with(|| {
            let ppem = ppem_q as f32 / 64.0;
            if hinting {
                let options = HintOptions::auto()
                    .with_target(RasterTarget::Light)
                    .with_preserve_linear_metrics(true);
                ScalerFont::hinted(font, ppem, options)
            } else {
                ScalerFont::unhinted(font, Some(ppem))
            }
        })
    }

    /// Shape and measure `text`. Results are cached per string and style.
    pub fn layout(&mut self, text: &str, style: TextStyle, scale: f32) -> Rc<TextLayout> {
        let key = Self::style_key(style, scale);
        if let Some(hit) = self.layouts.get(&key).and_then(|m| m.get(text)) {
            return hit.clone();
        }
        let layout = Rc::new(self.shape(text, key, scale));
        if self.layout_count >= MAX_CACHED_LAYOUTS {
            self.layouts.clear();
            self.layout_count = 0;
        }
        self.layouts
            .entry(key)
            .or_default()
            .insert(text.to_owned(), layout.clone());
        self.layout_count += 1;
        layout
    }

    pub fn measure(&mut self, text: &str, style: TextStyle, scale: f32) -> f32 {
        self.layout(text, style, scale).width
    }

    /// Like [`layout`](Self::layout), shortened with an ellipsis to fit
    /// `max_width` logical pixels.
    pub fn layout_fit(
        &mut self,
        text: &str,
        style: TextStyle,
        scale: f32,
        max_width: f32,
        elide: Elide,
    ) -> Rc<TextLayout> {
        let full = self.layout(text, style, scale);
        if full.width <= max_width {
            return full;
        }
        let chars: Vec<char> = text.chars().collect();
        let build = |n: usize| -> String {
            match elide {
                Elide::End => {
                    let mut s: String = chars[..n].iter().collect();
                    let trimmed = s.trim_end().len();
                    s.truncate(trimmed);
                    s.push('…');
                    s
                }
                Elide::Start => {
                    let mut s = String::from("…");
                    s.extend(chars[chars.len() - n..].iter());
                    s
                }
            }
        };
        // Largest kept-character count whose elided form still fits.
        let (mut lo, mut hi) = (0usize, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.layout(&build(mid), style, scale).width <= max_width {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        self.layout(&build(lo), style, scale)
    }

    fn shape(&mut self, text: &str, key: StyleKey, scale: f32) -> TextLayout {
        let ppem = key.ppem_q as f32 / 64.0;
        // Vertical metrics come from the scaler so they match what is drawn.
        let (ascent, descent, cap_height) = {
            let scaler = self.scaler(key.face, key.ppem_q);
            let m = scaler.metrics();
            let line = m.h_line().unwrap_or_default();
            let cap = m.cap_height().unwrap_or(line.ascender * 0.75);
            (line.ascender, -line.descender, cap)
        };

        let face = self.face(key.face);
        let units = ppem / face.upem;
        let shaper = harfrust::ShaperFont::new(&face.font);
        let mut buffer = harfrust::Buffer::new();
        buffer.push_str(text);
        buffer.guess_segment_properties();
        let features = [harfrust::Feature::new(Tag::new(b"tnum"), 1, ..)];
        let options = harfrust::ShapeOptions::new();
        let options = if key.tabular {
            options.features(&features)
        } else {
            options
        };
        // A shaping failure leaves the buffer unshaped; drawing nothing is
        // the only sensible fallback for a label.
        let shaped = harfrust::shape(&shaper, &mut buffer, options).is_ok();

        let mut glyphs = Vec::new();
        let mut pen = 0.0f32;
        if shaped {
            glyphs.reserve(buffer.len());
            for (info, pos) in buffer.glyph_infos().iter().zip(buffer.glyph_positions()) {
                glyphs.push((
                    info.glyph_id,
                    pen + pos.x_offset as f32 * units,
                    pos.y_offset as f32 * units,
                ));
                pen += pos.x_advance as f32 * units;
            }
        }

        TextLayout {
            width: pen / scale,
            cap_height: cap_height / scale,
            ascent: ascent / scale,
            descent: descent / scale,
            face: key.face,
            ppem_q: key.ppem_q,
            glyphs,
        }
    }

    /// Break `text` into lines no wider than `max_width`, on spaces where
    /// possible and inside a word only when the word alone is too long (a
    /// file path, say). At most `max_lines` are returned; whatever does not
    /// fit stays on the last line for the caller to elide.
    pub fn wrap(
        &mut self,
        text: &str,
        style: TextStyle,
        scale: f32,
        max_width: f32,
        max_lines: usize,
    ) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        let mut line = String::new();
        let max_lines = max_lines.max(1);
        let mut words = text
            .split_whitespace()
            .map(str::to_owned)
            .collect::<std::collections::VecDeque<_>>();
        while let Some(word) = words.pop_front() {
            if lines.len() + 1 == max_lines {
                // Last line: take everything that is left.
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(&word);
                for rest in words.drain(..) {
                    line.push(' ');
                    line.push_str(&rest);
                }
                break;
            }
            let candidate = if line.is_empty() {
                word.clone()
            } else {
                format!("{line} {word}")
            };
            if self.measure(&candidate, style, scale) <= max_width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                words.push_front(word);
                continue;
            }
            // A single word wider than the line: split it where it stops
            // fitting and carry the remainder over.
            let mut cut = 0;
            for (i, c) in word.char_indices() {
                let end = i + c.len_utf8();
                if self.measure(&word[..end], style, scale) > max_width && cut > 0 {
                    break;
                }
                cut = end;
            }
            lines.push(word[..cut].to_owned());
            if cut < word.len() {
                words.push_front(word[cut..].to_owned());
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        lines
    }

    /// Draw `layout` with its left edge at `pos.x` and baseline at `pos.y`
    /// (logical pixels).
    pub fn draw(&mut self, canvas: &mut Canvas, layout: &TextLayout, pos: Point, color: Color) {
        if canvas.is_null() || color.a == 0 {
            return;
        }
        let (x0, y0) = canvas.dev(pos);
        let baseline = y0.round();
        let light = color.luma() >= 128;
        for &(glyph, gx, gy) in &layout.glyphs {
            let x = x0 + gx;
            let mut ix = x.floor();
            let mut bin = ((x - ix) * SUBPIXEL_BINS as f32).round() as u32;
            if bin == SUBPIXEL_BINS {
                bin = 0;
                ix += 1.0;
            }
            let key = GlyphKey {
                face: layout.face,
                ppem_q: layout.ppem_q,
                glyph,
                bin: bin as u8,
            };
            let Some(bitmap) = self.glyph(key) else {
                continue;
            };
            let dx = ix as i32 + bitmap.left;
            let dy = (baseline - gy.round()) as i32 - bitmap.top;
            let lut = if light { Some(&self.lut_light) } else { None };
            canvas.blend_mask_lut(&bitmap.data, bitmap.w, bitmap.h, dx, dy, color, lut);
        }
    }

    fn glyph(&mut self, key: GlyphKey) -> Option<Rc<GlyphBitmap>> {
        if let Some(hit) = self.glyphs.get(&key) {
            return hit.clone();
        }
        let bitmap = self.rasterize(key).map(Rc::new);
        self.glyphs.insert(key, bitmap.clone());
        bitmap
    }

    fn rasterize(&mut self, key: GlyphKey) -> Option<GlyphBitmap> {
        let mut outline = std::mem::take(&mut self.outline);
        outline.reset();
        let drawn = {
            let scaler = self.scaler(key.face, key.ppem_q);
            scaler
                .outline(GlyphId::new(key.glyph))
                .map(|o| o.draw(DrawMemory::Scratch, &mut outline).is_ok())
                .unwrap_or(false)
        };
        let result = if drawn && outline.has_area() {
            let sub = key.bin as f32 / SUBPIXEL_BINS as f32;
            Some(outline.rasterize(&mut self.raster, sub))
        } else {
            None
        };
        self.outline = outline;
        result
    }
}

impl Canvas<'_> {
    /// [`blend_mask`](Canvas::blend_mask) with an optional coverage curve.
    pub(crate) fn blend_mask_lut(
        &mut self,
        mask: &[u8],
        mw: u32,
        mh: u32,
        dx: i32,
        dy: i32,
        color: Color,
        lut: Option<&[u8; 256]>,
    ) {
        match lut {
            None => self.blend_mask(mask, mw, mh, dx, dy, color),
            Some(lut) => {
                // Glyph bitmaps are tiny; remapping into a stack buffer keeps
                // the blend loop itself free of the extra lookup.
                let mut tmp = [0u8; 4096];
                if mask.len() <= tmp.len() {
                    for (d, s) in tmp.iter_mut().zip(mask) {
                        *d = lut[*s as usize];
                    }
                    self.blend_mask(&tmp[..mask.len()], mw, mh, dx, dy, color);
                } else {
                    let mapped: Vec<u8> = mask.iter().map(|s| lut[*s as usize]).collect();
                    self.blend_mask(&mapped, mw, mh, dx, dy, color);
                }
            }
        }
    }
}

fn coverage_lut(gamma: f32) -> [u8; 256] {
    let mut lut = [0u8; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        *v = ((i as f32 / 255.0).powf(gamma) * 255.0).round() as u8;
    }
    lut
}

// --- Outline capture and rasterization -------------------------------------

#[derive(Clone, Copy)]
enum Cmd {
    Move(f32, f32),
    Line(f32, f32),
    Quad(f32, f32, f32, f32),
    Cubic(f32, f32, f32, f32, f32, f32),
    Close,
}

/// Glyph outline in device pixels, y up, as delivered by the scaler.
struct Outline {
    cmds: Vec<Cmd>,
    min_x: f32,
    min_y: f32,
    max_x: f32,
    max_y: f32,
}

impl Default for Outline {
    fn default() -> Self {
        Outline {
            cmds: Vec::new(),
            min_x: f32::MAX,
            min_y: f32::MAX,
            max_x: f32::MIN,
            max_y: f32::MIN,
        }
    }
}

impl Outline {
    fn reset(&mut self) {
        self.cmds.clear();
        self.min_x = f32::MAX;
        self.min_y = f32::MAX;
        self.max_x = f32::MIN;
        self.max_y = f32::MIN;
    }

    fn grow(&mut self, x: f32, y: f32) {
        self.min_x = self.min_x.min(x);
        self.min_y = self.min_y.min(y);
        self.max_x = self.max_x.max(x);
        self.max_y = self.max_y.max(y);
    }

    fn has_area(&self) -> bool {
        !self.cmds.is_empty() && self.max_x > self.min_x && self.max_y > self.min_y
    }

    fn rasterize(&self, raster: &mut Rasterizer, sub: f32) -> GlyphBitmap {
        let left = (self.min_x + sub).floor() as i32;
        let right = (self.max_x + sub).ceil() as i32;
        let top = self.max_y.ceil() as i32;
        let bottom = self.min_y.floor() as i32;
        let w = (right - left).max(1) as usize;
        let h = (top - bottom).max(1) as usize;
        raster.reset(w, h);

        let map = |x: f32, y: f32| point(x + sub - left as f32, top as f32 - y);
        let mut start = point(0.0, 0.0);
        let mut cur = start;
        let mut open = false;
        for cmd in &self.cmds {
            match *cmd {
                Cmd::Move(x, y) => {
                    if open && cur != start {
                        raster.draw_line(cur, start);
                    }
                    start = map(x, y);
                    cur = start;
                    open = true;
                }
                Cmd::Line(x, y) => {
                    let p = map(x, y);
                    raster.draw_line(cur, p);
                    cur = p;
                }
                Cmd::Quad(cx, cy, x, y) => {
                    let p = map(x, y);
                    raster.draw_quad(cur, map(cx, cy), p);
                    cur = p;
                }
                Cmd::Cubic(ax, ay, bx, by, x, y) => {
                    let p = map(x, y);
                    raster.draw_cubic(cur, map(ax, ay), map(bx, by), p);
                    cur = p;
                }
                Cmd::Close => {
                    if cur != start {
                        raster.draw_line(cur, start);
                    }
                    cur = start;
                    open = false;
                }
            }
        }
        if open && cur != start {
            raster.draw_line(cur, start);
        }

        let mut data = vec![0u8; w * h];
        raster.for_each_pixel(|i, a| {
            data[i] = (a.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        });
        GlyphBitmap {
            left,
            top,
            w: w as u32,
            h: h as u32,
            data,
        }
    }
}

impl PathSink for Outline {
    fn move_to(&mut self, x: f32, y: f32) {
        self.grow(x, y);
        self.cmds.push(Cmd::Move(x, y));
    }

    fn line_to(&mut self, x: f32, y: f32) {
        self.grow(x, y);
        self.cmds.push(Cmd::Line(x, y));
    }

    fn quad_to(&mut self, cx0: f32, cy0: f32, x: f32, y: f32) {
        self.grow(cx0, cy0);
        self.grow(x, y);
        self.cmds.push(Cmd::Quad(cx0, cy0, x, y));
    }

    fn curve_to(&mut self, cx0: f32, cy0: f32, cx1: f32, cy1: f32, x: f32, y: f32) {
        self.grow(cx0, cy0);
        self.grow(cx1, cy1);
        self.grow(x, y);
        self.cmds.push(Cmd::Cubic(cx0, cy0, cx1, cy1, x, y));
    }

    fn close(&mut self) {
        self.cmds.push(Cmd::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping_breaks_on_spaces_and_inside_overlong_words() {
        let mut fonts = Fonts::new();
        let style = TextStyle::new(12.0, Weight::Medium);
        let width = fonts.measure("one two three", style, 1.0) + 1.0;
        let lines = fonts.wrap("one two three four five six", style, 1.0, width, 8);
        assert_eq!(lines, vec!["one two three", "four five six"]);
        for line in &lines {
            assert!(fonts.measure(line, style, 1.0) <= width);
        }
        // A path has no spaces: it is split, never dropped.
        let path = "/a/very/long/path/that/keeps/going/and/going/file.mp4";
        let lines = fonts.wrap(path, style, 1.0, 90.0, 8);
        assert!(lines.len() > 1);
        assert_eq!(lines.concat(), path);
        // The line budget is honoured; the last line keeps the remainder.
        let lines = fonts.wrap("one two three four five six", style, 1.0, width, 1);
        assert_eq!(lines, vec!["one two three four five six"]);
        assert!(fonts.wrap("", style, 1.0, 100.0, 3).is_empty());
    }

    const BODY: TextStyle = TextStyle::new(13.0, Weight::Regular);

    #[test]
    fn measures_and_caches() {
        let mut fonts = Fonts::new();
        let a = fonts.layout("Record", BODY, 1.0);
        let b = fonts.layout("Record", BODY, 1.0);
        assert!(Rc::ptr_eq(&a, &b));
        assert!(a.width > 30.0 && a.width < 60.0, "width {}", a.width);
        assert!(
            a.cap_height > 8.0 && a.cap_height < 11.0,
            "cap {}",
            a.cap_height
        );
    }

    #[test]
    fn tabular_digits_share_one_width() {
        let mut fonts = Fonts::new();
        let style = BODY.tabular();
        let w1 = fonts.measure("11:11.1", style, 1.0);
        let w2 = fonts.measure("00:00.0", style, 1.0);
        assert!((w1 - w2).abs() < 0.01, "{w1} vs {w2}");
        // Proportional digits do differ, proving the feature is what did it.
        let p1 = fonts.measure("1111", BODY, 1.0);
        let p2 = fonts.measure("0000", BODY, 1.0);
        assert!((p1 - p2).abs() > 1.0, "{p1} vs {p2}");
    }

    #[test]
    fn elides_to_fit() {
        let mut fonts = Fonts::new();
        let text = "/home/someone/Pictures/Screen recordings";
        let full = fonts.measure(text, BODY, 1.0);
        let end = fonts.layout_fit(text, BODY, 1.0, full / 2.0, Elide::End);
        let start = fonts.layout_fit(text, BODY, 1.0, full / 2.0, Elide::Start);
        assert!(end.width <= full / 2.0 && end.width > full / 4.0);
        assert!(start.width <= full / 2.0 && start.width > full / 4.0);
    }

    #[test]
    fn draws_ink() {
        let mut fonts = Fonts::new();
        let mut buf = vec![0u8; 80 * 24 * 4];
        let mut canvas = Canvas::new(&mut buf, 80, 24, 1.0);
        let layout = fonts.layout("Hi", BODY, 1.0);
        fonts.draw(
            &mut canvas,
            &layout,
            Point { x: 4.0, y: 16.0 },
            Color::WHITE,
        );
        assert!(
            buf.chunks_exact(4).any(|p| p[3] > 200),
            "no opaque text pixels"
        );
    }
}
