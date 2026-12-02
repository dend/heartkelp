//! The widget set. Every control in the app is one of these, drawn from the
//! tokens in `theme.rs`; screens never paint a control by hand.
//!
//! Each widget comes in two halves: a `draw_*` function that paints a given
//! visual state onto any canvas, and an interactive wrapper on [`Ui`] that
//! derives that state from the pointer. Overlay layers, which are painted
//! outside a pass, use the `draw_*` half directly.

use crate::gfx::text::Elide;
use crate::gfx::{Canvas, Color, Fonts, Icon, Point, Rect, TextStyle, draw_icon, pt, rect};
use crate::platform::CursorIcon;
use crate::theme::{self, neutral};

use super::{Align, Id, Response, Ui};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// The record action: red, pill-shaped.
    Record,
    /// The affirmative action of a screen: accent fill.
    Primary,
    /// Ordinary actions: neutral fill.
    Secondary,
    /// Low-emphasis actions: no fill until hovered.
    Ghost,
}

/// Visual state of a pressable control, each 0..=1.
#[derive(Clone, Copy, Debug)]
pub struct Look {
    pub hover: f32,
    pub press: f32,
    pub enabled: bool,
}

impl Look {
    pub const REST: Look = Look {
        hover: 0.0,
        press: 0.0,
        enabled: true,
    };
}

/// Draw text aligned in a rectangle, optically centred on its cap height.
pub fn draw_label(
    canvas: &mut Canvas,
    fonts: &mut Fonts,
    r: Rect,
    text: &str,
    style: TextStyle,
    color: Color,
    align: Align,
) -> f32 {
    let scale = canvas.scale();
    let layout = fonts.layout_fit(text, style, scale, r.w.max(0.0), Elide::End);
    let x = match align {
        Align::Left => r.x,
        Align::Center => ((r.x + (r.w - layout.width) / 2.0) * scale).round() / scale,
        Align::Right => ((r.right() - layout.width) * scale).round() / scale,
    };
    fonts.draw(
        canvas,
        &layout,
        pt(x, r.cy() + layout.cap_height / 2.0),
        color,
    );
    layout.width
}

fn button_colors(kind: ButtonKind, look: Look) -> (Color, Color) {
    if !look.enabled {
        let fill = if kind == ButtonKind::Ghost {
            Color::TRANSPARENT
        } else {
            neutral::N800
        };
        return (fill, theme::TEXT_DISABLED);
    }
    let (rest, hover, pressed, text) = match kind {
        ButtonKind::Record => (
            theme::RECORD,
            theme::RECORD_HOVER,
            theme::RECORD_PRESSED,
            theme::ON_RECORD,
        ),
        ButtonKind::Primary => (
            theme::ACCENT,
            theme::ACCENT_HOVER,
            theme::ACCENT_PRESSED,
            theme::ON_ACCENT,
        ),
        ButtonKind::Secondary => (
            theme::CONTROL,
            theme::CONTROL_HOVER,
            theme::CONTROL_PRESSED,
            theme::TEXT,
        ),
        ButtonKind::Ghost => (
            theme::CONTROL.with_alpha(0.0),
            theme::CONTROL_HOVER,
            theme::CONTROL_PRESSED,
            theme::TEXT_SECONDARY,
        ),
    };
    let fill = rest.mix(hover, look.hover).mix(pressed, look.press);
    let text = if kind == ButtonKind::Ghost {
        text.mix(theme::TEXT, look.hover.max(look.press))
    } else {
        text
    };
    (fill, text)
}

/// A labelled button, optionally with a leading icon.
pub fn draw_button(
    canvas: &mut Canvas,
    fonts: &mut Fonts,
    r: Rect,
    kind: ButtonKind,
    look: Look,
    icon: Option<Icon>,
    label: &str,
) {
    let (fill, text) = button_colors(kind, look);
    let radius = if kind == ButtonKind::Record {
        r.h / 2.0
    } else {
        theme::R_MD
    };
    canvas.fill_rrect(r, radius, fill);

    let style = if matches!(kind, ButtonKind::Record | ButtonKind::Primary) {
        theme::BODY_STRONG
    } else {
        theme::LABEL
    };
    let scale = canvas.scale();
    let label_w = if label.is_empty() {
        0.0
    } else {
        fonts.measure(label, style, scale)
    };
    let gap = if icon.is_some() && !label.is_empty() {
        7.0
    } else {
        0.0
    };
    let icon_w = if icon.is_some() { theme::ICON } else { 0.0 };
    let content = icon_w + gap + label_w;
    let mut x = (r.x + (r.w - content) / 2.0).round();
    if let Some(icon) = icon {
        draw_icon(
            canvas,
            icon,
            rect(x, r.y, theme::ICON, r.h),
            theme::ICON,
            text,
        );
        x += icon_w + gap;
    }
    if !label.is_empty() {
        draw_label(
            canvas,
            fonts,
            rect(x, r.y, label_w + 1.0, r.h),
            label,
            style,
            text,
            Align::Left,
        );
    }
}

/// A square, icon-only button.
pub fn draw_icon_button(canvas: &mut Canvas, r: Rect, look: Look, icon: Icon, tint: Option<Color>) {
    let (fill, color) = button_colors(ButtonKind::Ghost, look);
    canvas.fill_rrect(r, theme::R_MD, fill);
    let color = match tint {
        Some(t) if look.enabled => t,
        _ => color,
    };
    draw_icon(canvas, icon, r, theme::ICON, color);
}

/// A row of keyboard hints, centred in `r`: each key drawn as a small cap
/// followed by what it does ("Enter" record, "Esc" cancel).
pub fn draw_key_hints(canvas: &mut Canvas, fonts: &mut Fonts, r: Rect, hints: &[(&str, &str)]) {
    const CAP_H: f32 = 18.0;
    const CAP_PAD: f32 = 6.0;
    let scale = canvas.scale();
    let widths: Vec<(f32, f32)> = hints
        .iter()
        .map(|(key, what)| {
            (
                fonts.measure(key, theme::CAPTION, scale).ceil() + 2.0 * CAP_PAD,
                fonts.measure(what, theme::LABEL, scale).ceil(),
            )
        })
        .collect();
    let total: f32 = widths
        .iter()
        .map(|(k, w)| k + theme::S1 + 2.0 + w)
        .sum::<f32>()
        + theme::S4 * hints.len().saturating_sub(1) as f32;
    let mut x = (r.x + (r.w - total) / 2.0).round();
    for ((key, what), (key_w, what_w)) in hints.iter().zip(widths) {
        let cap = rect(x, (r.cy() - CAP_H / 2.0).round(), key_w, CAP_H);
        canvas.fill_rrect(cap, 5.0, neutral::N700);
        canvas.stroke_rrect(cap, 5.0, 1.0, theme::HAIRLINE);
        draw_label(
            canvas,
            fonts,
            cap,
            key,
            theme::CAPTION,
            theme::TEXT_SECONDARY,
            Align::Center,
        );
        x += key_w + theme::S1 + 2.0;
        draw_label(
            canvas,
            fonts,
            rect(x, r.y, what_w + 1.0, r.h),
            what,
            theme::LABEL,
            theme::TEXT_TERTIARY,
            Align::Left,
        );
        x += what_w + theme::S4;
    }
}

/// Shadow, background and hairline of a floating panel.
pub fn draw_panel(canvas: &mut Canvas, r: Rect, radius: f32) {
    let (a, k) = (&theme::SHADOW_AMBIENT, &theme::SHADOW_KEY);
    canvas.shadow(r, radius, a.blur, a.dy, a.color);
    canvas.shadow(r, radius, k.blur, k.dy, k.color);
    canvas.fill_rrect(r, radius, theme::BG);
    canvas.stroke_rrect(r, radius, 1.0, theme::HAIRLINE);
}

/// A thin determinate progress bar.
pub fn draw_progress(canvas: &mut Canvas, r: Rect, fraction: f32, color: Color) {
    let radius = r.h / 2.0;
    canvas.fill_rrect(r, radius, neutral::N700);
    let w = (r.w * fraction.clamp(0.0, 1.0)).max(if fraction > 0.0 { r.h } else { 0.0 });
    if w > 0.0 {
        canvas.fill_rrect(rect(r.x, r.y, w, r.h), radius, color);
    }
}

/// A determinate progress ring: a full track with `fraction` of it drawn
/// in `color`, clockwise from the top.
pub fn draw_ring(
    canvas: &mut Canvas,
    center: Point,
    radius: f32,
    width: f32,
    fraction: f32,
    color: Color,
) {
    canvas.stroke_circle(center, radius, width, neutral::N700);
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction > 0.0 {
        canvas.stroke_arc(center, radius, 0.0, fraction, width, color);
    }
}

/// Knob radius of a slider at rest.
const KNOB: f32 = 7.0;

/// A horizontal slider at `value` (0..=1). `look.hover` grows the knob.
pub fn draw_slider(canvas: &mut Canvas, r: Rect, value: f32, look: Look) {
    let value = value.clamp(0.0, 1.0);
    let track = rect(r.x, r.cy() - 2.0, r.w, 4.0);
    let x = r.x + KNOB + value * (r.w - 2.0 * KNOB);
    let (rail, fill, knob) = if look.enabled {
        (
            neutral::N700,
            neutral::N400.mix(neutral::N300, look.hover),
            neutral::N50,
        )
    } else {
        (neutral::N800, neutral::N700, neutral::N600)
    };
    canvas.fill_rrect(track, 2.0, rail);
    canvas.fill_rrect(
        rect(track.x, track.y, (x - track.x).max(4.0), 4.0),
        2.0,
        fill,
    );
    let radius = KNOB + look.hover.max(look.press);
    if look.enabled {
        // A soft contact shadow lifts the knob off the track.
        canvas.fill_circle(pt(x, r.cy() + 1.0), radius + 1.0, Color::rgba(0, 0, 0, 70));
    }
    canvas.fill_circle(pt(x, r.cy()), radius, knob);
}

/// What a [`Ui::swatch`] shows.
#[derive(Clone, Copy)]
pub enum SwatchFill<'a> {
    /// The "nothing" choice: an empty chip with a slash.
    Empty,
    /// Its picture is not ready yet.
    Pending,
    /// Opaque BGRx pixels, `width` x `height`, the size of the swatch in
    /// device pixels.
    Pixels(&'a [u8], u32, u32),
}

/// The rectangle of segment `index` of `count` in a segmented control
/// occupying `r` (for anchoring tooltips).
pub fn segment_rect(r: Rect, count: usize, index: usize) -> Rect {
    let inner = r.inset(SEGMENT_PAD);
    let w = (inner.w / count.max(1) as f32).floor();
    rect(inner.x + index as f32 * w, inner.y, w, inner.h)
}

const SEGMENT_PAD: f32 = 2.0;

pub struct Segment<'a> {
    pub icon: Option<Icon>,
    pub label: &'a str,
}

impl Ui<'_, '_> {
    /// Hover/press state for a control, animated.
    pub fn look(&mut self, id: Id, r: &Response, enabled: bool) -> Look {
        let hover = self.animate_bool(id ^ 0x1, r.hovered && enabled, theme::T_FAST);
        let press = self.animate_bool(
            id ^ 0x2,
            r.held && r.hovered && enabled,
            theme::T_FAST * 0.6,
        );
        if r.hovered && enabled {
            self.set_cursor(CursorIcon::Pointer);
        }
        Look {
            hover,
            press,
            enabled,
        }
    }

    pub fn button(
        &mut self,
        id: Id,
        r: Rect,
        kind: ButtonKind,
        icon: Option<Icon>,
        label: &str,
        enabled: bool,
    ) -> Response {
        let mut resp = self.interact(id, r);
        let look = self.look(id, &resp, enabled);
        draw_button(self.canvas, self.fonts, r, kind, look, icon, label);
        if !enabled {
            resp.clicked = false;
        }
        resp
    }

    pub fn icon_button(&mut self, id: Id, r: Rect, icon: Icon, tooltip: &str) -> Response {
        self.icon_button_tinted(id, r, icon, tooltip, None, true)
    }

    pub fn icon_button_tinted(
        &mut self,
        id: Id,
        r: Rect,
        icon: Icon,
        tooltip: &str,
        tint: Option<Color>,
        enabled: bool,
    ) -> Response {
        let mut resp = self.interact(id, r);
        let look = self.look(id, &resp, enabled);
        draw_icon_button(self.canvas, r, look, icon, tint);
        if !tooltip.is_empty() {
            self.tooltip(id, r, resp.hovered, tooltip);
        }
        if !enabled {
            resp.clicked = false;
        }
        resp
    }

    /// Mutually exclusive options. Returns the newly chosen index, if the
    /// user picked one this pass.
    pub fn segmented(
        &mut self,
        id: Id,
        r: Rect,
        items: &[Segment],
        selected: usize,
    ) -> Option<usize> {
        self.segmented_masked(id, r, items, selected, 0)
    }

    /// [`segmented`](Self::segmented) with some options unavailable: bit
    /// `i` of `disabled` greys out item `i` and makes it unclickable.
    pub fn segmented_masked(
        &mut self,
        id: Id,
        r: Rect,
        items: &[Segment],
        selected: usize,
        disabled: u32,
    ) -> Option<usize> {
        self.canvas.fill_rrect(r, theme::R_MD, neutral::N900);
        let inner = r.inset(SEGMENT_PAD);
        let seg_w = (inner.w / items.len().max(1) as f32).floor();

        // The thumb glides to the selected segment.
        let pos = self.animate(id, selected as f32, theme::T_BASE);
        let thumb = rect(inner.x + pos * seg_w, inner.y, seg_w, inner.h);
        self.canvas
            .fill_rrect(thumb, theme::R_SM, theme::CONTROL_PRESSED);
        self.canvas
            .stroke_rrect(thumb, theme::R_SM, 1.0, theme::HAIRLINE);

        let mut picked = None;
        for (i, item) in items.iter().enumerate() {
            let cell = rect(inner.x + i as f32 * seg_w, inner.y, seg_w, inner.h);
            let item_id = id ^ ((i as u64 + 1) << 8);
            let enabled = disabled & (1 << i) == 0;
            let resp = self.interact(item_id, cell);
            if resp.hovered && enabled {
                self.set_cursor(CursorIcon::Pointer);
            }
            if resp.clicked && i != selected && enabled {
                picked = Some(i);
            }
            // Text brightens with proximity of the thumb and on hover.
            let near = (1.0 - (pos - i as f32).abs()).clamp(0.0, 1.0);
            let hover = self.animate_bool(item_id ^ 0x1, resp.hovered && enabled, theme::T_FAST);
            let color = if enabled {
                theme::TEXT_SECONDARY.mix(theme::TEXT, near.max(hover * 0.6))
            } else {
                theme::TEXT_DISABLED
            };

            let label_w = self.text_width(item.label, theme::LABEL);
            let icon_w = if item.icon.is_some() {
                theme::ICON + 7.0
            } else {
                0.0
            };
            let mut x = (cell.x + (cell.w - icon_w - label_w) / 2.0).round();
            if let Some(icon) = item.icon {
                draw_icon(
                    self.canvas,
                    icon,
                    rect(x, cell.y, theme::ICON, cell.h),
                    theme::ICON,
                    color,
                );
                x += icon_w;
            }
            self.label(
                rect(x, cell.y, label_w + 1.0, cell.h),
                item.label,
                theme::LABEL,
                color,
                Align::Left,
            );
        }
        picked
    }

    /// An on/off switch. Returns `true` when clicked.
    pub fn toggle(&mut self, id: Id, r: Rect, on: bool) -> bool {
        let track = r.centered(34.0, 20.0);
        let resp = self.interact(id, track.outset(4.0));
        if resp.hovered {
            self.set_cursor(CursorIcon::Pointer);
        }
        let t = self.animate_bool(id, on, theme::T_BASE);
        let hover = self.animate_bool(id ^ 0x1, resp.hovered, theme::T_FAST);
        let off = neutral::N700.mix(neutral::N600, hover);
        let fill = off.mix(theme::ACCENT.mix(theme::ACCENT_HOVER, hover), t);
        self.canvas.fill_rrect(track, 10.0, fill);
        let knob_x = track.x + 10.0 + t * (track.w - 20.0);
        self.canvas.fill_circle(
            pt(knob_x, track.cy()),
            7.0,
            neutral::N50.mix(theme::ON_ACCENT, 0.0),
        );
        resp.clicked
    }

    /// A slider over 0..=1. Returns `true` while the user changes it.
    pub fn slider(&mut self, id: Id, r: Rect, value: &mut f32, enabled: bool) -> bool {
        let resp = self.interact(id, r);
        let look = self.look(id, &resp, enabled);
        let span = (r.w - 2.0 * KNOB).max(1.0);
        let knob_x = r.x + KNOB + value.clamp(0.0, 1.0) * span;
        // Remember where on the knob it was grabbed, so it does not jump
        // under the pointer; a press on the bare track moves it there.
        let grab = id ^ 0x5;
        if resp.pressed {
            let dx = self.press_origin().x - knob_x;
            self.set_anim(grab, if dx.abs() <= KNOB + 3.0 { dx } else { 0.0 });
        }
        let mut changed = false;
        if resp.held
            && enabled
            && let Some(p) = self.pointer()
        {
            let dx = self.mem.anims.get(&grab).copied().unwrap_or(0.0);
            let v = ((p.x - dx - r.x - KNOB) / span).clamp(0.0, 1.0);
            // Whole percents: fine enough to look continuous, coarse
            // enough that a value can be found again.
            let v = (v * 100.0).round() / 100.0;
            if v != *value {
                *value = v;
                changed = true;
            }
        }
        let look = Look {
            press: if resp.held { 1.0 } else { look.press },
            ..look
        };
        draw_slider(self.canvas, r, *value, look);
        changed
    }

    /// A choice shown as a small picture. Returns `true` when clicked.
    pub fn swatch(
        &mut self,
        id: Id,
        r: Rect,
        fill: SwatchFill,
        selected: bool,
        tooltip: &str,
    ) -> bool {
        let resp = self.interact(id, r);
        if resp.hovered {
            self.set_cursor(CursorIcon::Pointer);
        }
        let sel = self.animate_bool(id ^ 0x3, selected, theme::T_BASE);
        let hover = self.animate_bool(id ^ 0x1, resp.hovered, theme::T_FAST);
        // Selected: an accent ring, with the picture drawn smaller so a
        // gap of background separates the two.
        let inset = (sel * 4.0 * self.scale).round() / self.scale;
        let inner = r.inset(inset);
        match fill {
            SwatchFill::Pixels(data, w, h) => {
                self.canvas.set_clip(Some(inner));
                self.canvas.blit(data, w, h, pt(r.x, r.y));
                self.canvas.set_clip(None);
                self.canvas.round_corners(inner, theme::R_SM, theme::BG);
            }
            SwatchFill::Pending => self.canvas.fill_rrect(inner, theme::R_SM, neutral::N800),
            SwatchFill::Empty => {
                self.canvas.fill_rrect(inner, theme::R_SM, theme::BG_WELL);
                draw_icon(
                    self.canvas,
                    Icon::Slash,
                    inner,
                    theme::ICON,
                    neutral::N500.mix(neutral::N300, hover.max(sel)),
                );
            }
        }
        let edge = theme::HAIRLINE.mix(theme::HAIRLINE_STRONG, hover);
        self.canvas.stroke_rrect(inner, theme::R_SM, 1.0, edge);
        if sel > 0.0 {
            self.canvas
                .stroke_rrect(r, theme::R_SM + 4.0, 2.0, theme::ACCENT.fade(sel));
        }
        if !tooltip.is_empty() {
            self.tooltip(id, r, resp.hovered, tooltip);
        }
        resp.clicked && !selected
    }

    /// Word-wrapped text, top-aligned in `r`, at most `max_lines` lines
    /// (the last one ends in an ellipsis if text is left over). Returns
    /// the height used.
    pub fn paragraph(
        &mut self,
        r: Rect,
        text: &str,
        style: TextStyle,
        color: Color,
        align: Align,
        line_height: f32,
        max_lines: usize,
    ) -> f32 {
        let lines = self.fonts.wrap(text, style, self.scale, r.w, max_lines);
        for (i, line) in lines.iter().enumerate() {
            let row = rect(r.x, r.y + i as f32 * line_height, r.w, line_height);
            self.label(row, line, style, color, align);
        }
        lines.len() as f32 * line_height
    }
}
