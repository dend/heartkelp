//! Immediate-mode UI core.
//!
//! A screen is a function that runs once per pass: it lays out rectangles,
//! asks [`Ui::interact`] what the pointer is doing to each, and draws the
//! result straight away. There is no widget tree and no retained layout —
//! the only state that survives between passes lives in [`Memory`] (which
//! widget is being pressed, and the animation values).
//!
//! Animations are plain values eased towards a target each pass. While any
//! value is still moving the pass asks to be run again on the next frame
//! callback, so motion is paced by the compositor and costs nothing once
//! it settles.

pub mod widgets;

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use crate::gfx::text::{Elide, TextLayout};
use crate::gfx::{Canvas, Color, Fonts, Icon, Point, Rect, TextStyle, draw_icon, pt};
use crate::platform::{BTN_LEFT, CursorIcon, Frame, Input, Key, KeyPress};
use crate::theme;

pub type Id = u64;

/// Stable widget identity from a name.
pub fn id(name: &str) -> Id {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

/// Identity for the `index`-th member of a named group.
pub fn id_n(name: &str, index: usize) -> Id {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    index.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// State that persists between passes, one per surface.
#[derive(Default)]
pub struct Memory {
    /// The widget the left button went down on, until it is released.
    active: Option<Id>,
    /// Pointer position when `active` was pressed, and the value the widget
    /// chose to remember at that moment (drag origins).
    press_origin: Point,
    anims: HashMap<Id, f32>,
    /// Hover tracking for tooltips: widget, since when, and the tooltip to
    /// show once it has been hovered long enough.
    hover: Option<(Id, f64)>,
    pending_tooltip: Option<(Rect, String)>,
    /// The window's static backdrop (shadow, panel, hairline) as pixels.
    backdrop: Option<([u32; 9], Vec<u8>)>,
    /// Regions kept as pixels by [`Ui::cached`]: what they showed, where,
    /// and the pixels.
    kept: HashMap<Id, (u64, [u32; 4], Vec<u8>)>,
}

impl Memory {
    pub fn is_dragging(&self, id: Id) -> bool {
        self.active == Some(id)
    }

    pub fn anything_active(&self) -> bool {
        self.active.is_some()
    }

    /// Forget a press in progress (the surface lost the pointer to the
    /// compositor, e.g. for a window move).
    pub fn cancel_active(&mut self) {
        self.active = None;
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Response {
    pub hovered: bool,
    /// Pressed on this widget and still held.
    pub held: bool,
    /// The press began this pass.
    pub pressed: bool,
    /// Pressed and released on this widget.
    pub clicked: bool,
    /// The press ended this pass, wherever the pointer was.
    pub released: bool,
}

pub struct Ui<'a, 'c> {
    pub canvas: &'a mut Canvas<'c>,
    pub fonts: &'a mut Fonts,
    pub input: &'a Input,
    pub mem: &'a mut Memory,
    pub scale: f32,
    /// Content size of the surface in logical pixels.
    pub size: (f32, f32),
    cursor: Option<CursorIcon>,
    repaint_in: Option<f32>,
    /// Set when a widget consumed the press, so the background does not
    /// also treat it as the start of a window drag.
    press_consumed: bool,
}

impl<'a, 'c> Ui<'a, 'c> {
    pub fn new(frame: &'a mut Frame<'c>, fonts: &'a mut Fonts, mem: &'a mut Memory) -> Ui<'a, 'c> {
        mem.pending_tooltip = None;
        Ui {
            scale: frame.scale,
            size: frame.size,
            input: frame.input,
            canvas: &mut frame.canvas,
            fonts,
            mem,
            cursor: None,
            repaint_in: None,
            press_consumed: false,
        }
    }

    /// Finish the pass: returns the cursor to show and when to repaint.
    pub fn finish(self) -> (Option<CursorIcon>, Option<f32>) {
        if self.input.down & BTN_LEFT == 0 {
            self.mem.active = None;
        }
        (self.cursor, self.repaint_in)
    }

    pub fn bounds(&self) -> Rect {
        Rect {
            x: 0.0,
            y: 0.0,
            w: self.size.0,
            h: self.size.1,
        }
    }

    pub fn set_cursor(&mut self, icon: CursorIcon) {
        self.cursor = Some(icon);
    }

    /// Ask for another pass after `seconds` (0 = next frame).
    pub fn request_repaint(&mut self, seconds: f32) {
        self.repaint_in = Some(self.repaint_in.map_or(seconds, |t| t.min(seconds)));
    }

    pub fn press_consumed(&self) -> bool {
        self.press_consumed
    }

    /// Pointer position when the active widget was pressed.
    pub fn press_origin(&self) -> Point {
        self.mem.press_origin
    }

    pub fn pointer(&self) -> Option<Point> {
        self.input.pointer
    }

    /// First unmodified press of `key` this pass, if any.
    pub fn key(&self, key: Key) -> bool {
        self.input
            .keys
            .iter()
            .any(|k| k.key == key && !k.mods.ctrl && !k.mods.alt)
    }

    /// `Ctrl` + `key`.
    pub fn ctrl_key(&self, key: Key) -> bool {
        self.input.keys.iter().any(|k| k.key == key && k.mods.ctrl)
    }

    pub fn keys(&self) -> &[KeyPress] {
        &self.input.keys
    }

    /// Draw the window's panel (shadow, background, hairline).
    ///
    /// The soft shadow is by far the most expensive thing a window draws
    /// and never changes between frames, so the finished backdrop is kept
    /// as pixels and simply copied back on later passes. Must be the first
    /// thing drawn in a pass.
    pub fn panel(&mut self, r: Rect, radius: f32) {
        self.panel_with(r, radius, 0, |_| {});
    }

    /// [`panel`](Self::panel) plus whatever else never changes: `fixed`
    /// draws on top of the panel and its result is kept with it. `version`
    /// must change whenever `fixed` would draw something different.
    pub fn panel_with(
        &mut self,
        r: Rect,
        radius: f32,
        version: u64,
        fixed: impl FnOnce(&mut Canvas),
    ) {
        if self.canvas.is_null() {
            return;
        }
        let (w, h) = self.canvas.device_size();
        let key = [
            w,
            h,
            r.x.to_bits(),
            r.y.to_bits(),
            r.w.to_bits(),
            r.h.to_bits(),
            radius.to_bits() ^ self.scale.to_bits().rotate_left(13),
            version as u32,
            (version >> 32) as u32,
        ];
        if let Some((k, saved)) = &self.mem.backdrop
            && *k == key
            && self.canvas.restore(saved)
        {
            return;
        }
        widgets::draw_panel(self.canvas, r, radius);
        fixed(self.canvas);
        if let Some(pixels) = self.canvas.snapshot() {
            self.mem.backdrop = Some((key, pixels));
        }
    }

    /// Draw a region that rarely changes, keeping its pixels between
    /// passes.
    ///
    /// `draw` both handles input for and paints everything inside `r`. It
    /// is skipped, and the kept pixels put back, when nothing in there can
    /// have changed: `key` (a digest of every piece of state `draw` shows)
    /// is the same as last time, the pointer is elsewhere, no press is in
    /// progress, and nothing inside was still animating. `draw` must not
    /// read the keyboard and must paint only inside `r`.
    pub fn cached(&mut self, id: Id, r: Rect, key: u64, draw: impl FnOnce(&mut Self)) {
        let pointer_inside = self.input.pointer.is_some_and(|p| r.contains(p));
        let quiet = !pointer_inside && self.mem.active.is_none() && !self.canvas.is_null();
        let area = self.canvas.device_rect(r);
        if quiet
            && let Some((k, kept_area, pixels)) = self.mem.kept.get(&id)
            && (*k, *kept_area) == (key, area)
            && self.canvas.copy_in(area, pixels)
        {
            return;
        }
        // Run it, watching for anything inside asking to be drawn again.
        let outer = self.repaint_in.take();
        draw(self);
        let settled = self.repaint_in.is_none();
        if let Some(t) = outer {
            self.request_repaint(t);
        }
        if quiet && settled {
            let (_, _, mut pixels) = self.mem.kept.remove(&id).unwrap_or_default();
            if self.canvas.copy_out(area, &mut pixels) {
                self.mem.kept.insert(id, (key, area, pixels));
            }
        } else {
            // Hover states, a drag in flight, a fade: not worth keeping.
            self.mem.kept.remove(&id);
        }
    }

    // --- Interaction --------------------------------------------------------

    /// Pointer interaction for one rectangle.
    pub fn interact(&mut self, id: Id, rect: Rect) -> Response {
        let inside = self.input.pointer.is_some_and(|p| rect.contains(p));
        let free = self.mem.active.is_none() || self.mem.active == Some(id);
        let mut r = Response {
            hovered: inside && free,
            ..Default::default()
        };

        if r.hovered && self.input.pressed & BTN_LEFT != 0 && self.mem.active.is_none() {
            self.mem.active = Some(id);
            self.mem.press_origin = self.input.pointer.unwrap_or_default();
            self.press_consumed = true;
            r.pressed = true;
        }
        if self.mem.active == Some(id) {
            if self.input.released & BTN_LEFT != 0 || self.input.down & BTN_LEFT == 0 {
                r.released = true;
                r.clicked = inside;
                self.mem.active = None;
            } else {
                r.held = true;
            }
        }
        r
    }

    /// Ease a stored value towards `target`. `seconds` is roughly how long
    /// a full transition takes.
    pub fn animate(&mut self, id: Id, target: f32, seconds: f32) -> f32 {
        let value = self.mem.anims.entry(id).or_insert(target);
        if (*value - target).abs() < 0.004 {
            *value = target;
            return target;
        }
        // Exponential approach: frame-rate independent and never overshoots.
        let k = 1.0 - (-self.input.dt.max(0.001) * 4.6 / seconds.max(0.01)).exp();
        *value += (target - *value) * k;
        let out = *value;
        self.request_repaint(0.0);
        out
    }

    /// Like [`animate`](Self::animate) for a boolean state; returns 0..=1.
    pub fn animate_bool(&mut self, id: Id, on: bool, seconds: f32) -> f32 {
        self.animate(id, if on { 1.0 } else { 0.0 }, seconds)
    }

    /// Jump an animated value without easing.
    pub fn set_anim(&mut self, id: Id, value: f32) {
        self.mem.anims.insert(id, value);
    }

    // --- Text ----------------------------------------------------------------

    pub fn layout(&mut self, text: &str, style: TextStyle) -> std::rc::Rc<TextLayout> {
        self.fonts.layout(text, style, self.scale)
    }

    pub fn text_width(&mut self, text: &str, style: TextStyle) -> f32 {
        self.fonts.measure(text, style, self.scale)
    }

    /// Draw `text` inside `rect`: aligned horizontally, optically centred
    /// vertically on its cap height, shortened with an ellipsis if needed.
    /// Returns the drawn width.
    pub fn label(
        &mut self,
        rect: Rect,
        text: &str,
        style: TextStyle,
        color: Color,
        align: Align,
    ) -> f32 {
        self.label_elided(rect, text, style, color, align, Elide::End)
    }

    pub fn label_elided(
        &mut self,
        rect: Rect,
        text: &str,
        style: TextStyle,
        color: Color,
        align: Align,
        elide: Elide,
    ) -> f32 {
        let layout = self
            .fonts
            .layout_fit(text, style, self.scale, rect.w.max(0.0), elide);
        let x = match align {
            Align::Left => rect.x,
            Align::Center => rect.x + (rect.w - layout.width) / 2.0,
            Align::Right => rect.right() - layout.width,
        };
        let baseline = rect.cy() + layout.cap_height / 2.0;
        // Whole-pixel x for centred and right-aligned text keeps short
        // labels from shimmering as neighbours change width.
        let x = if align == Align::Left {
            x
        } else {
            (x * self.scale).round() / self.scale
        };
        self.fonts
            .draw(self.canvas, &layout, pt(x, baseline), color);
        layout.width
    }

    pub fn icon(&mut self, icon: Icon, rect: Rect, color: Color) {
        draw_icon(self.canvas, icon, rect, theme::ICON, color);
    }

    // --- Tooltips ------------------------------------------------------------

    /// Offer a tooltip for a hovered widget. It appears after a short
    /// dwell and is drawn by [`draw_tooltip`](Self::draw_tooltip) at the end
    /// of the pass, on top of everything else.
    pub fn tooltip(&mut self, id: Id, anchor: Rect, hovered: bool, text: &str) {
        const DWELL: f64 = 0.55;
        if !hovered || self.mem.active.is_some() {
            if self.mem.hover.is_some_and(|(h, _)| h == id) {
                self.mem.hover = None;
            }
            return;
        }
        let since = match self.mem.hover {
            Some((h, t)) if h == id => t,
            _ => {
                self.mem.hover = Some((id, self.input.time));
                self.input.time
            }
        };
        let waited = self.input.time - since;
        if waited >= DWELL {
            self.mem.pending_tooltip = Some((anchor, text.to_owned()));
        } else {
            self.request_repaint((DWELL - waited) as f32 + 0.01);
        }
    }

    /// Draw the tooltip requested this pass, centred under its anchor and
    /// kept within `within` horizontally. Call last.
    pub fn draw_tooltip(&mut self, within: Rect) {
        let Some((anchor, text)) = self.mem.pending_tooltip.take() else {
            return;
        };
        let width = self.text_width(&text, theme::LABEL) + 2.0 * theme::S2;
        let height = 24.0;
        let x = (anchor.cx() - width / 2.0)
            .round()
            .clamp(within.x, (within.right() - width).max(within.x));
        let r = Rect {
            x,
            y: anchor.bottom() + 6.0,
            w: width,
            h: height,
        };
        self.canvas
            .shadow(r, theme::R_SM, 8.0, 2.0, Color::rgba(0, 0, 0, 90));
        self.canvas.fill_rrect(r, theme::R_SM, theme::neutral::N700);
        self.canvas
            .stroke_rrect(r, theme::R_SM, 1.0, theme::HAIRLINE);
        self.label(r, &text, theme::LABEL, theme::TEXT, Align::Center);
    }
}
