//! The overlay: everything Heartkelp draws on top of the live desktop.
//!
//! One see-through surface, two roles:
//!
//! - **Select**: the desktop dims and the user drags out a region. The
//!   scrim is four compositor-scaled layers around the selection, so
//!   dragging only moves layers — the desktop underneath keeps running and
//!   is never copied or frozen.
//! - **Chrome**: while recording, an outline just outside the captured
//!   region plus a small control pill, placed outside the region whenever
//!   there is room so neither ends up in the recording. Only the pill
//!   accepts input; every other click goes straight to the desktop.

use std::hash::{Hash, Hasher};
use std::time::Duration;

use crate::capture::{self, Target};
use crate::gfx::{Canvas, Color, Icon, Rect, draw_icon, pt, rect};
use crate::platform::{
    CursorIcon, Frame, InputRegion, Key, LayerContent, LayerSpec, OutputGeometry, SurfaceId,
};
use crate::theme::{self, neutral};
use crate::ui::widgets::{
    ButtonKind, Look, draw_button, draw_icon_button, draw_key_hints, draw_label, draw_panel,
};
use crate::ui::{Align, Memory, Ui, id};

use super::selector::{self, Drag, HANDLES};
use super::{Action, App, Stage};

// Layer ids. Order in the stack follows the order they are declared in a pass.
const L_DIM: u32 = 1; // ..=4
const L_EDGE: u32 = 5; // ..=8
const L_CROSS: u32 = 9; // ..=10
const L_HANDLE: u32 = 11; // ..=18
const L_SIZE: u32 = 20;
const L_BAR: u32 = 21;
const L_HINT: u32 = 22;
const L_OUTLINE: u32 = 30; // ..=33
const L_COUNTDOWN: u32 = 40;
const L_HUD: u32 = 41;
const L_MARKER: u32 = 50;

/// Margin a painted layer keeps around its panel for the shadow.
const SH: f32 = 20.0;
const BAR_SIZE: (f32, f32) = (268.0, 44.0);
const HUD_SIZE: (f32, f32) = (176.0, 40.0);
const HANDLE: f32 = 11.0;
const OUTLINE: f32 = 2.0;
/// How long before recording starts the countdown clears the screen.
const CLEAR_BEFORE_START: f64 = 0.2;

// Calibration marker: three blocks of colours no desktop is likely to show
// side by side.
const MARKER_BLOCK: f32 = 4.0;
const MARKER: [Color; 3] = [
    Color::rgba(255, 0, 160, 255),
    Color::rgba(0, 255, 160, 255),
    Color::rgba(160, 0, 255, 255),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Select,
    Chrome,
}

#[derive(Clone, Copy)]
struct BarLook {
    cancel: Look,
    done: Look,
    record: Look,
}

#[derive(Clone, Copy)]
struct HudLook {
    pause: Look,
    stop: Look,
}

#[derive(Clone, PartialEq)]
enum HudState {
    /// Session opening or toolbar clearing the shot.
    Starting,
    Countdown(u32),
    Recording,
    Paused,
    Finishing,
}

pub struct Overlay {
    pub id: SurfaceId,
    pub size: Option<(f32, f32)>,
    /// A calibration marker is being shown and looked for.
    pub calibrating: bool,
    mem: Memory,
    role: Role,
    /// Selection in overlay-local logical pixels.
    selection: Option<Rect>,
    /// A remembered region, adopted once the overlay's size is known.
    initial: Option<Rect>,
    drag: Option<Drag>,
    before_drag: Option<Rect>,
    /// Captured region in chrome role; `None` records the whole screen.
    region: Option<Rect>,
    bar: BarLook,
    hud: HudLook,
    hud_state: HudState,
    hud_text: String,
    size_text: String,
}

impl Overlay {
    fn new(id: SurfaceId, role: Role) -> Overlay {
        let rest = Look::REST;
        Overlay {
            id,
            size: None,
            calibrating: false,
            mem: Memory::default(),
            role,
            selection: None,
            initial: None,
            drag: None,
            before_drag: None,
            region: None,
            bar: BarLook {
                cancel: rest,
                done: rest,
                record: rest,
            },
            hud: HudLook {
                pause: rest,
                stop: rest,
            },
            hud_state: HudState::Starting,
            hud_text: String::new(),
            size_text: String::new(),
        }
    }

    pub fn selecting(id: SurfaceId, initial: Option<Rect>) -> Overlay {
        Overlay {
            initial,
            ..Overlay::new(id, Role::Select)
        }
    }

    pub fn chrome(id: SurfaceId, region: Option<Rect>) -> Overlay {
        Overlay {
            region,
            ..Overlay::new(id, Role::Chrome)
        }
    }

    /// Turn a selector into recording chrome in place: same surface, so
    /// nothing flickers between "selected" and "recording".
    pub fn become_chrome(&mut self, region: Option<Rect>) {
        self.role = Role::Chrome;
        self.region = region;
        self.drag = None;
        self.mem = Memory::default();
    }

    pub fn set_region(&mut self, region: Option<Rect>) {
        self.region = region;
    }

    /// The current selection, if it is a usable one.
    pub fn selection(&self) -> Option<Rect> {
        self.selection.filter(|r| selector::is_valid(*r))
    }
}

fn hash_of(parts: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// Quantise a look so tiny animation steps do not repaint a layer.
fn q(look: Look) -> (u8, u8, bool) {
    (
        (look.hover * 12.0) as u8,
        (look.press * 12.0) as u8,
        look.enabled,
    )
}

fn solid(id: u32, r: Rect, color: Color) -> LayerSpec {
    LayerSpec {
        id,
        rect: r,
        content: LayerContent::Solid(color),
    }
}

fn painted(id: u32, r: Rect, version: u64) -> LayerSpec {
    LayerSpec {
        id,
        rect: r,
        content: LayerContent::Paint { version },
    }
}

fn bar_buttons(bar: Rect) -> (Rect, Rect, Rect) {
    let mut r = bar.inset(6.0);
    let record = r.cut_right(104.0);
    r.cut_right(theme::S2);
    let done = r.cut_right(64.0);
    r.cut_right(theme::S1);
    (r, done, record)
}

fn hud_buttons(hud: Rect) -> (Rect, Rect) {
    let mut r = hud.inset(6.0);
    let stop = r.cut_right(28.0);
    r.cut_right(theme::S1);
    let pause = r.cut_right(28.0);
    (pause, stop)
}

pub(super) fn frame(app: &mut App, frame: &mut Frame) {
    let Some(role) = app.overlay.as_ref().map(|o| o.role) else {
        return;
    };
    match role {
        Role::Select => select_frame(app, frame),
        Role::Chrome => chrome_frame(app, frame),
    }
}

fn pixel_scale(output: &Option<OutputGeometry>) -> f32 {
    output
        .as_ref()
        .map_or(1.0, |o| o.pixel_size.0 as f32 / o.size.0.max(1) as f32)
}

fn marker_layer(layers: &mut Vec<LayerSpec>, calibrating: bool) {
    let r = if calibrating {
        rect(0.0, 0.0, 3.0 * MARKER_BLOCK, MARKER_BLOCK)
    } else {
        Rect::ZERO
    };
    layers.push(painted(L_MARKER, r, 1));
}

fn select_frame(app: &mut App, frame: &mut Frame) {
    let App {
        fonts,
        overlay,
        actions,
        output,
        ..
    } = app;
    let Some(o) = overlay.as_mut() else { return };
    let Some((w, h)) = o.size else { return };
    let bounds = rect(0.0, 0.0, w, h);
    if let Some(initial) = o.initial.take() {
        o.selection = selector::fit_into(initial, bounds);
    }
    let scale = pixel_scale(output);
    let Overlay {
        mem,
        selection,
        drag,
        before_drag,
        bar,
        size_text,
        calibrating,
        ..
    } = o;
    let mut ui = Ui::new(frame, fonts, mem);
    let mut cursor = CursorIcon::Crosshair;

    // --- Action bar: only for a settled selection ------------------------------
    let settled = selection.filter(|r| selector::is_valid(*r) && drag.is_none());
    let mut bar_rect = None;
    let mut over_bar = false;
    if let Some(s) = settled {
        let br = selector::place_bar(s, bounds, BAR_SIZE, theme::S3);
        let (cancel_r, done_r, record_r) = bar_buttons(br);
        let rc = ui.interact(id("sel.cancel"), cancel_r);
        let rd = ui.interact(id("sel.done"), done_r);
        let rr = ui.interact(id("sel.record"), record_r);
        *bar = BarLook {
            cancel: ui.look(id("sel.cancel"), &rc, true),
            done: ui.look(id("sel.done"), &rd, true),
            record: ui.look(id("sel.record"), &rr, true),
        };
        if rc.clicked {
            actions.push(Action::CloseSelector { keep: false });
        }
        if rd.clicked {
            actions.push(Action::CloseSelector { keep: true });
        }
        if rr.clicked {
            actions.push(Action::StartRecording);
        }
        // The bar's own background swallows presses so they do not begin a
        // new selection underneath it.
        let rb = ui.interact(id("sel.bar"), br);
        over_bar = rb.hovered || rc.hovered || rd.hovered || rr.hovered;
        if rc.hovered || rd.hovered || rr.hovered {
            cursor = CursorIcon::Pointer;
        } else if over_bar {
            cursor = CursorIcon::Default;
        }
        bar_rect = Some(br);
    }

    // --- Selection itself --------------------------------------------------------
    let canvas = ui.interact(id("sel.canvas"), bounds);
    if canvas.pressed {
        *before_drag = *selection;
        *drag = Some(selector::begin_drag(*selection, ui.press_origin()));
    }
    if let (Some(d), Some(p)) = (*drag, ui.pointer()) {
        let origin = ui.press_origin();
        let moved = (p.x - origin.x).abs().max((p.y - origin.y).abs()) >= selector::DRAG_THRESHOLD;
        match d {
            // A rubber band only replaces the selection once it is clearly
            // a drag and not a stray click.
            Drag::New { .. } if !moved => {}
            _ => *selection = Some(selector::apply_drag(d, p, bounds)),
        }
        cursor = match d {
            Drag::New { .. } => CursorIcon::Crosshair,
            Drag::Move { .. } => CursorIcon::Grabbing,
            Drag::Resize { handle, .. } => handle.cursor(),
        };
    }
    if canvas.released {
        if !selection.is_some_and(selector::is_valid) {
            *selection = *before_drag;
        }
        *drag = None;
    }
    if drag.is_none()
        && !over_bar
        && let (Some(s), Some(p)) = (*selection, ui.pointer())
    {
        if let Some(handle) = selector::hit_handle(s, p) {
            cursor = handle.cursor();
        } else if s.contains(p) {
            cursor = CursorIcon::Grab;
        }
    }

    // --- Keyboard ----------------------------------------------------------------
    if ui.key(Key::Escape) {
        actions.push(Action::CloseSelector { keep: false });
    }
    if ui.key(Key::Enter) && selection.is_some_and(selector::is_valid) {
        actions.push(Action::StartRecording);
    }
    if let Some(s) = *selection {
        for k in ui.keys() {
            let step = if k.mods.shift { 10.0 } else { 1.0 };
            let (dx, dy) = match k.key {
                Key::Left => (-step, 0.0),
                Key::Right => (step, 0.0),
                Key::Up => (0.0, -step),
                Key::Down => (0.0, step),
                _ => continue,
            };
            *selection = Some(selector::nudge(s, dx, dy, bounds));
        }
    }

    // --- Layers --------------------------------------------------------------------
    let mut layers = Vec::with_capacity(24);
    let sel = *selection;
    let rubber = matches!(drag, Some(Drag::New { .. }));
    match sel {
        None => {
            layers.push(solid(L_DIM, bounds, theme::SCRIM));
            for i in 1..4 {
                layers.push(solid(L_DIM + i, Rect::ZERO, theme::SCRIM));
            }
        }
        Some(s) => {
            layers.push(solid(L_DIM, rect(0.0, 0.0, w, s.y), theme::SCRIM));
            layers.push(solid(
                L_DIM + 1,
                rect(0.0, s.bottom(), w, h - s.bottom()),
                theme::SCRIM,
            ));
            layers.push(solid(L_DIM + 2, rect(0.0, s.y, s.x, s.h), theme::SCRIM));
            layers.push(solid(
                L_DIM + 3,
                rect(s.right(), s.y, w - s.right(), s.h),
                theme::SCRIM,
            ));
        }
    }
    // A one-pixel frame hugging the selection from the outside, so the
    // selected pixels are exactly the ones left undimmed.
    let edge = Color::rgba(255, 255, 255, 235);
    let s = sel.unwrap_or(Rect::ZERO);
    let edges = if sel.is_some() {
        [
            rect(s.x - 1.0, s.y - 1.0, s.w + 2.0, 1.0),
            rect(s.x - 1.0, s.bottom(), s.w + 2.0, 1.0),
            rect(s.x - 1.0, s.y, 1.0, s.h),
            rect(s.right(), s.y, 1.0, s.h),
        ]
    } else {
        [Rect::ZERO; 4]
    };
    for (i, r) in edges.into_iter().enumerate() {
        layers.push(solid(L_EDGE + i as u32, r, edge));
    }
    // Guide lines through the pointer while nothing is selected yet.
    let guide = Color::rgba(255, 255, 255, 70);
    let cross = match (sel, drag.is_none(), ui.pointer()) {
        (None, true, Some(p)) => [
            rect(p.x.round(), 0.0, 1.0, h),
            rect(0.0, p.y.round(), w, 1.0),
        ],
        _ => [Rect::ZERO; 2],
    };
    layers.push(solid(L_CROSS, cross[0], guide));
    layers.push(solid(L_CROSS + 1, cross[1], guide));

    for (i, handle) in HANDLES.iter().enumerate() {
        let r = match sel {
            Some(s) if !rubber => {
                let c = handle.position(s);
                rect(
                    (c.x - HANDLE / 2.0).round(),
                    (c.y - HANDLE / 2.0).round(),
                    HANDLE,
                    HANDLE,
                )
            }
            _ => Rect::ZERO,
        };
        layers.push(painted(L_HANDLE + i as u32, r, 1));
    }

    // Size readout in real pixels, above the selection's corner (or tucked
    // inside when there is no room above).
    match sel {
        Some(s) if s.w >= 1.0 && s.h >= 1.0 => {
            *size_text = format!(
                "{} × {}",
                (s.w * scale).round() as i32,
                (s.h * scale).round() as i32
            );
            let tw = (ui.text_width(size_text, theme::LABEL_NUM) + 2.0 * theme::S2).round();
            let y = if s.y >= 24.0 + theme::S2 + 1.0 {
                s.y - 24.0 - theme::S2
            } else {
                s.y + theme::S2
            };
            let x = if s.y >= 24.0 + theme::S2 + 1.0 {
                s.x - 1.0
            } else {
                s.x + theme::S2
            };
            let x = x.clamp(0.0, (w - tw).max(0.0));
            layers.push(painted(L_SIZE, rect(x, y, tw, 24.0), hash_of(&*size_text)));
        }
        _ => layers.push(painted(L_SIZE, Rect::ZERO, 0)),
    }

    match bar_rect {
        Some(br) => {
            let version = hash_of((q(bar.cancel), q(bar.done), q(bar.record)));
            layers.push(painted(L_BAR, br.outset(SH), version));
        }
        None => layers.push(painted(L_BAR, Rect::ZERO, 0)),
    }

    let hint = if sel.is_none() && drag.is_none() {
        bounds.centered(264.0 + 2.0 * SH, 68.0 + 2.0 * SH)
    } else {
        Rect::ZERO
    };
    layers.push(painted(L_HINT, hint, 1));
    marker_layer(&mut layers, *calibrating);

    ui.set_cursor(cursor);
    let (cursor, repaint) = ui.finish();
    frame.out.cursor = cursor;
    frame.out.repaint_in = repaint;
    frame.out.layers = layers;
    frame.out.input_region = Some(InputRegion::Full);
}

fn format_timer(seconds: f64) -> String {
    let tenths = (seconds * 10.0).floor() as u64;
    format!(
        "{:02}:{:02}.{}",
        tenths / 600,
        (tenths / 10) % 60,
        tenths % 10
    )
}

/// `mm:ss`, for when tenths would cost more than they are worth.
fn format_clock(seconds: f64) -> String {
    let s = seconds.floor() as u64;
    format!("{:02}:{:02}", s / 60, s % 60)
}

fn chrome_frame(app: &mut App, frame: &mut Frame) {
    let App {
        fonts,
        overlay,
        actions,
        stage,
        cfg,
        recorder,
        ..
    } = app;
    let Some(o) = overlay.as_mut() else { return };
    let Some((w, h)) = o.size else { return };
    let bounds = rect(0.0, 0.0, w, h);
    let now = frame.input.time;
    let region = o.region;

    let elapsed = recorder.as_ref().map_or(0.0, |r| r.clock.elapsed());
    let state = match *stage {
        // The numerals sit inside the shot, so they must be gone (and the
        // compositor must have delivered a clean frame) before frame zero.
        Stage::Arming { go_at } if cfg.countdown > 0 && go_at - now > CLEAR_BEFORE_START => {
            HudState::Countdown(((go_at - now).ceil().max(1.0)) as u32)
        }
        Stage::Recording if recorder.as_ref().is_some_and(|r| r.clock.is_paused()) => {
            HudState::Paused
        }
        Stage::Recording => HudState::Recording,
        Stage::Finishing => HudState::Finishing,
        _ => HudState::Starting,
    };
    let live = matches!(state, HudState::Recording | HudState::Paused);

    // Controls sit outside the captured region whenever there is room.
    let hud_rect = match region {
        Some(r) => selector::place_bar(r.outset(OUTLINE), bounds, HUD_SIZE, theme::S3),
        None => rect(
            ((w - HUD_SIZE.0) / 2.0).round(),
            h - HUD_SIZE.1 - theme::S6,
            HUD_SIZE.0,
            HUD_SIZE.1,
        ),
    };
    let (pause_r, stop_r) = hud_buttons(hud_rect);

    let Overlay {
        mem,
        hud,
        hud_state,
        hud_text,
        calibrating,
        ..
    } = o;
    let mut ui = Ui::new(frame, fonts, mem);
    let can_stop = state != HudState::Finishing;
    let rs = ui.interact(id("hud.stop"), stop_r);
    let rp = ui.interact(id("hud.pause"), pause_r);
    *hud = HudLook {
        pause: ui.look(id("hud.pause"), &rp, live),
        stop: ui.look(id("hud.stop"), &rs, can_stop),
    };
    if rs.clicked && can_stop {
        actions.push(Action::StopRecording);
    }
    if rp.clicked && live {
        actions.push(Action::TogglePause);
    }
    // Only reachable while the overlay still has keyboard focus, i.e.
    // before the user clicks into whatever they are recording.
    if live && ui.key(Key::Space) {
        actions.push(Action::TogglePause);
    }
    if can_stop && (ui.key(Key::Enter) || ui.key(Key::Escape)) {
        actions.push(Action::StopRecording);
    }

    // When the pill cannot avoid the captured area, every change to it is
    // a change to the recording. Tick once a second there instead of ten
    // times, so a still screen stays a still (and tiny) GIF.
    let in_shot = region.is_none_or(|r| !r.intersect(&hud_rect).is_empty());
    let tick = if in_shot { 1.0 } else { 0.1 };
    *hud_text = match &state {
        HudState::Starting => "Starting…".to_owned(),
        HudState::Countdown(n) => format!("Starting in {n}"),
        HudState::Recording | HudState::Paused if in_shot => format_clock(elapsed),
        HudState::Recording | HudState::Paused => format_timer(elapsed),
        HudState::Finishing => "Finishing…".to_owned(),
    };
    *hud_state = state.clone();
    match state {
        // Wake exactly when the displayed value next changes.
        HudState::Recording => ui.request_repaint((tick - (elapsed % tick)).max(0.01) as f32),
        HudState::Countdown(_) | HudState::Starting => ui.request_repaint(0.05),
        _ => {}
    }

    let mut layers = Vec::with_capacity(8);
    let outline_color = match state {
        HudState::Recording => theme::RECORD,
        HudState::Paused => theme::WARNING,
        _ => Color::rgba(255, 255, 255, 235),
    };
    let edges = match region {
        Some(r) => {
            let o = r.outset(OUTLINE);
            [
                rect(o.x, o.y, o.w, OUTLINE),
                rect(o.x, r.bottom(), o.w, OUTLINE),
                rect(o.x, r.y, OUTLINE, r.h),
                rect(r.right(), r.y, OUTLINE, r.h),
            ]
        }
        None => [Rect::ZERO; 4],
    };
    for (i, r) in edges.into_iter().enumerate() {
        layers.push(solid(L_OUTLINE + i as u32, r, outline_color));
    }

    match &state {
        HudState::Countdown(n) => {
            let centre = region.unwrap_or(bounds).centered(168.0, 168.0);
            layers.push(painted(L_COUNTDOWN, centre, *n as u64));
        }
        _ => layers.push(painted(L_COUNTDOWN, Rect::ZERO, 0)),
    }

    let state_tag = match state {
        HudState::Starting => 0u8,
        HudState::Countdown(_) => 1,
        HudState::Recording => 2,
        HudState::Paused => 3,
        HudState::Finishing => 4,
    };
    let version = hash_of((&*hud_text, state_tag, q(hud.pause), q(hud.stop)));
    layers.push(painted(L_HUD, hud_rect.outset(SH), version));
    marker_layer(&mut layers, *calibrating);

    let (cursor, repaint) = ui.finish();
    frame.out.cursor = cursor;
    frame.out.repaint_in = repaint;
    frame.out.layers = layers;
    frame.out.input_region = Some(InputRegion::Rects(vec![hud_rect]));
}

pub(super) fn paint_layer(app: &mut App, layer: u32, canvas: &mut Canvas, size: (f32, f32)) {
    let App { fonts, overlay, .. } = app;
    let Some(o) = overlay.as_ref() else { return };
    let full = rect(0.0, 0.0, size.0, size.1);
    let panel = full.inset(SH);
    match layer {
        l if (L_HANDLE..L_HANDLE + 8).contains(&l) => {
            // White knob with a dark rim so it reads on any background.
            canvas.fill_rrect(full, 3.5, Color::rgba(0, 0, 0, 110));
            canvas.fill_rrect(full.inset(1.0), 2.5, neutral::N50);
        }
        L_SIZE => {
            canvas.fill_rrect(full, theme::R_SM, theme::BG.with_alpha(0.92));
            draw_label(
                canvas,
                fonts,
                full,
                &o.size_text,
                theme::LABEL_NUM,
                theme::TEXT,
                Align::Center,
            );
        }
        L_BAR => {
            draw_panel(canvas, panel, 14.0);
            let (cancel, done, record) = bar_buttons(panel);
            draw_button(
                canvas,
                fonts,
                cancel,
                ButtonKind::Ghost,
                o.bar.cancel,
                None,
                "Cancel",
            );
            draw_button(
                canvas,
                fonts,
                done,
                ButtonKind::Secondary,
                o.bar.done,
                None,
                "Done",
            );
            draw_button(
                canvas,
                fonts,
                record,
                ButtonKind::Record,
                o.bar.record,
                Some(Icon::Record),
                "Record",
            );
        }
        L_HINT => {
            draw_panel(canvas, panel, 16.0);
            let mut r = panel.inset_xy(theme::S4, theme::S3);
            let top = r.cut_top(r.h / 2.0);
            draw_label(
                canvas,
                fonts,
                top,
                "Drag to select a region",
                theme::BODY_STRONG,
                theme::TEXT,
                Align::Center,
            );
            draw_key_hints(canvas, fonts, r, &[("Enter", "record"), ("Esc", "cancel")]);
        }
        L_COUNTDOWN => {
            if let HudState::Countdown(n) = o.hud_state {
                canvas.fill_circle(
                    full.center(),
                    full.w / 2.0 - 4.0,
                    Color::rgba(15, 16, 18, 190),
                );
                canvas.stroke_circle(
                    full.center(),
                    full.w / 2.0 - 4.5,
                    1.0,
                    theme::HAIRLINE_STRONG,
                );
                // Lining figures sit optically high; nudge down a touch.
                let r = full.translate(0.0, 2.0);
                draw_label(
                    canvas,
                    fonts,
                    r,
                    &n.to_string(),
                    theme::COUNTDOWN,
                    theme::TEXT,
                    Align::Center,
                );
            }
        }
        L_HUD => {
            draw_panel(canvas, panel, panel.h / 2.0);
            let (pause, stop) = hud_buttons(panel);
            let live = matches!(o.hud_state, HudState::Recording | HudState::Paused);
            let mut text = panel;
            text.cut_left(theme::S4);
            if live {
                // Status light, then the clock.
                let dot = text.cut_left(10.0);
                let color = if o.hud_state == HudState::Paused {
                    theme::WARNING
                } else {
                    theme::RECORD
                };
                canvas.fill_circle(pt(dot.x + 4.0, dot.cy()), 4.0, color);
                text.cut_left(theme::S1 + 2.0);
                draw_label(
                    canvas,
                    fonts,
                    text,
                    &o.hud_text,
                    theme::BODY_NUM,
                    theme::TEXT,
                    Align::Left,
                );
                let icon = if o.hud_state == HudState::Paused {
                    Icon::Play
                } else {
                    Icon::Pause
                };
                draw_icon_button(canvas, pause, o.hud.pause, icon, None);
            } else {
                text.w = (stop.x - theme::S2 - text.x).max(0.0);
                draw_label(
                    canvas,
                    fonts,
                    text,
                    &o.hud_text,
                    theme::LABEL,
                    theme::TEXT_SECONDARY,
                    Align::Left,
                );
            }
            // Stop: the one action that always matters, so it gets colour.
            if o.hud_state != HudState::Finishing {
                let look = o.hud.stop;
                let fill = theme::RECORD
                    .mix(theme::RECORD_HOVER, look.hover)
                    .mix(theme::RECORD_PRESSED, look.press);
                canvas.fill_rrect(stop, stop.h / 2.0, fill);
                let glyph = if live { Icon::Stop } else { Icon::Close };
                draw_icon(canvas, glyph, stop, 14.0, theme::ON_RECORD);
            }
        }
        L_MARKER => {
            for (i, color) in MARKER.iter().enumerate() {
                canvas.fill_rect(
                    rect(i as f32 * MARKER_BLOCK, 0.0, MARKER_BLOCK, MARKER_BLOCK),
                    *color,
                );
            }
        }
        _ => {}
    }
}

/// Find the calibration marker on `output` and return where the overlay's
/// origin therefore is, relative to that output.
///
/// Wayland does not tell a client where its window is, and a maximized
/// window starts at the work area (below a top bar, beside a dock) rather
/// than at the output's corner. Instead of guessing panel sizes, the
/// overlay shows a tiny marker at its own (0, 0) for a few frames and we
/// look for it in one captured frame of the output.
pub fn locate_marker(output: &OutputGeometry) -> Option<(i32, i32)> {
    // Returned in logical pixels relative to the output's own corner.
    let target = Target::Screen {
        connector: output.name.clone(),
        position: output.position,
        size: output.size,
    };
    let frame = capture::grab_frame(target, Duration::from_millis(1500)).ok()?;
    let (w, h) = (frame.width as usize, frame.height as usize);
    let scale = w as f32 / output.size.0.max(1) as f32;
    let block = ((MARKER_BLOCK * scale).round() as usize).max(1);
    crate::trace!(
        "calibrating on {}: frame {w}x{h}, scale {scale}",
        output.name
    );
    let near = |x: usize, y: usize, c: Color| {
        let o = (y * w + x) * 4;
        let p = &frame.data[o..o + 3];
        p[0].abs_diff(c.b) <= 8 && p[1].abs_diff(c.g) <= 8 && p[2].abs_diff(c.r) <= 8
    };
    // Sample the middle of each block so scaling seams do not matter.
    let mid = block / 2;
    for y in 0..h.saturating_sub(block) {
        for x in 0..w.saturating_sub(3 * block) {
            if near(x, y, MARKER[0])
                && near(x + mid, y + mid, MARKER[0])
                && near(x + block + mid, y + mid, MARKER[1])
                && near(x + 2 * block + mid, y + mid, MARKER[2])
            {
                let lx = (x as f32 / scale).round() as i32;
                let ly = (y as f32 / scale).round() as i32;
                return Some((lx, ly));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timer_formats_tenths_without_rounding_up() {
        assert_eq!(format_timer(0.0), "00:00.0");
        assert_eq!(format_timer(12.49), "00:12.4");
        assert_eq!(format_timer(59.99), "00:59.9");
        assert_eq!(format_timer(61.0), "01:01.0");
    }

    #[test]
    fn hud_buttons_stay_inside_the_pill() {
        let hud = rect(100.0, 50.0, HUD_SIZE.0, HUD_SIZE.1);
        let (pause, stop) = hud_buttons(hud);
        for b in [pause, stop] {
            assert!(
                b.x >= hud.x
                    && b.right() <= hud.right()
                    && b.y >= hud.y
                    && b.bottom() <= hud.bottom()
            );
        }
        assert!(pause.right() <= stop.x);
    }
}
