//! The review editor: watch the recording, shape it, export it.
//!
//! The window has two columns. On the left, the *stage* shows the finished
//! picture exactly as it will be exported (the same compositor draws both),
//! with the transport and the trim timeline beneath it. On the right, the
//! *inspector* holds the tools: a background to frame the recording on,
//! areas to blur out, a crop. Exporting takes the inspector over in three
//! steps: options, progress, result.
//!
//! Everything is time-based. Capture is damage-driven, so frames are
//! unevenly spaced; the playhead, the trim handles and the export all work
//! in seconds on the clip's own timeline, and "the frame at time t" is
//! simply the last one captured at or before t.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::backgrounds::CATALOG;
use crate::capture::Clip;
use crate::compose::{self, Target};
use crate::config::{Config, EXPORT_FPS_CHOICES, Quality, SCALE_CHOICES, display_path};
use crate::edit::{Aspect, Edit, FrameStyle, PxRect, Zone, ZoneStyle};
use crate::export::{self, Format, Job, Phase, Progress, Tools, format_bytes};
use crate::gfx::text::Elide;
use crate::gfx::{Color, Icon, Point, Rect, pt, rect};
use crate::platform::{BTN_LEFT, CursorIcon, Frame, Key, SurfaceId};
use crate::theme::{self, neutral};
use crate::ui::widgets::{ButtonKind, Segment, SwatchFill, draw_ring, segment_rect};
use crate::ui::{Align, Id, Memory, Response, Ui, id, id_n};

use super::player::{Player, Swatches};
use super::selector::{self, Drag, HANDLES, Handle};
use super::{Action, App};

const PAD: f32 = theme::S4;
const TOP: f32 = theme::S3;
const HEADER_H: f32 = theme::H_MD;
/// Between the stage column and the inspector.
const GAP: f32 = theme::S4;
const INSPECTOR_W: f32 = 256.0;
const TRANSPORT_H: f32 = theme::H_MD;
const TIMELINE_H: f32 = 48.0;
/// Everything in the left column below the stage.
const UNDER_STAGE: f32 = theme::S3 + TRANSPORT_H + theme::S2 + TIMELINE_H;
/// Room kept around the picture inside the stage, so it floats on the
/// backdrop and handles at its edges stay reachable.
const STAGE_MARGIN: f32 = theme::S3;
const STAGE_MIN_W: f32 = 480.0;
/// The stage grows with the display, between these sizes.
const STAGE_CAP_MIN: (f32, f32) = (960.0 + 2.0 * STAGE_MARGIN, 540.0 + 2.0 * STAGE_MARGIN);
const STAGE_CAP_MAX: (f32, f32) = (1440.0 + 2.0 * STAGE_MARGIN, 810.0 + 2.0 * STAGE_MARGIN);

const ROW_H: f32 = theme::H_SM;
const CAPTION_H: f32 = 16.0;
const STAT_H: f32 = 24.0;
const SWATCH: f32 = 36.0;
const SWATCH_COLUMNS: usize = 6;
/// Summary line, gap, button.
const FOOTER_H: f32 = CAPTION_H + theme::S2 + theme::H_LG;

/// Width of a trim handle.
const HANDLE_W: f32 = 12.0;
/// Shortest range the trim handles can be squeezed to, seconds.
const MIN_TRIM: f64 = 0.1;
/// A redaction smaller than this (source pixels) is treated as a slip.
const MIN_ZONE: u32 = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Background,
    Blur,
    Crop,
}

impl Tab {
    const ALL: [Tab; 3] = [Tab::Background, Tab::Blur, Tab::Crop];
}

/// What the inspector shows while no export is running or finished.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Panel {
    Edit,
    ExportOptions,
}

enum ExportState {
    Idle,
    Running {
        job: Job,
        format: Format,
        /// Platform clock when it began.
        started: f64,
        phase: Phase,
        done: usize,
        total: usize,
        bytes: u64,
    },
    Done {
        path: PathBuf,
        bytes: u64,
        seconds: f64,
        size: (u32, u32),
        /// Length of the exported range.
        length: f64,
        /// Whether the arrival animation has been started.
        shown: bool,
    },
    Failed(String),
}

/// A pointer drag on the stage.
#[derive(Clone, Copy, Debug)]
enum StageDrag {
    /// Moving or resizing redaction `index`.
    Zone {
        index: usize,
        drag: Drag,
    },
    /// Rubber-banding a new redaction; it joins the edit (as `index`) once
    /// it is big enough to be one.
    NewZone {
        anchor: Point,
        index: Option<usize>,
    },
    Crop {
        drag: Drag,
    },
}

/// Undo and redo. Edits are plain values, so history is a stack of them.
struct History {
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The edit as of the last time the pointer was up.
    committed: Edit,
}

pub struct Editor {
    pub id: SurfaceId,
    mem: Memory,
    s: State,
}

/// Everything about the editor except the UI's own memory, so screens can
/// borrow the two independently.
struct State {
    clip: Arc<Clip>,
    player: Player,
    swatches: Option<Swatches>,
    wake: Arc<dyn Fn() + Send + Sync>,
    /// Playhead, seconds.
    pos: f64,
    playing: bool,
    edit: Edit,
    history: History,
    tab: Tab,
    panel: Panel,
    /// The redaction being worked on.
    selected: Option<usize>,
    /// Style given to the next new redaction.
    zone_style: ZoneStyle,
    /// Shape the crop is held to (`Auto` = free).
    crop_shape: Aspect,
    drag: Option<StageDrag>,
    /// Pointer offset from the handle's edge when a trim drag began.
    grab_dx: f32,
    confirm_close: bool,
    export: ExportState,
    /// Whether this recording has been exported at least once.
    saved: bool,
    saved_path: Option<PathBuf>,
}

/// What a pass needs from the rest of the app.
struct Env<'a> {
    cfg: &'a mut Config,
    actions: &'a mut Vec<Action>,
    tools: &'a Tools,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Layout {
    width: f32,
    height: f32,
    stage: (f32, f32),
}

/// Height the inspector's tallest panel needs.
fn inspector_height() -> f32 {
    let rows = (CATALOG.len() + 1).div_ceil(SWATCH_COLUMNS) as f32;
    let grid = rows * SWATCH + (rows - 1.0) * theme::S2;
    let background_tab = CAPTION_H
        + theme::S2
        + grid
        + theme::S4
        + 3.0 * ROW_H
        + theme::S4
        + CAPTION_H
        + theme::S2
        + ROW_H;
    // Four option groups, the format's description, three summary rows.
    let options =
        4.0 * (CAPTION_H + theme::S2 + ROW_H) + 3.0 * theme::S3 + 2.0 * CAPTION_H + theme::S2;
    theme::H_MD + theme::S4 + background_tab.max(options) + theme::S4 + FOOTER_H
}

/// Size the window around the clip.
///
/// The stage is big enough to show the clip pixel for pixel with a frame
/// around it whenever the display allows; screen recordings are full of
/// small text and any resampling softens it. Larger clips are scaled down.
/// The window never outgrows `screen` (the output's logical size), and
/// never depends on the edit, so it does not jump about while editing.
fn layout(clip: &Clip, scale: f32, screen: Option<(i32, i32)>) -> Layout {
    let chrome_w = 2.0 * PAD + GAP + INSPECTOR_W;
    let chrome_h = TOP + HEADER_H + theme::S3 + UNDER_STAGE + PAD;
    let min_h = inspector_height() - UNDER_STAGE;
    let (cap_w, cap_h, sw, sh) = match screen {
        Some((w, h)) => (
            (w as f32 * 0.5).clamp(STAGE_CAP_MIN.0, STAGE_CAP_MAX.0),
            (h as f32 * 0.5).clamp(STAGE_CAP_MIN.1, STAGE_CAP_MAX.1),
            w as f32 * 0.9,
            h as f32 * 0.86,
        ),
        None => (STAGE_CAP_MIN.0, STAGE_CAP_MIN.1, f32::MAX, f32::MAX),
    };
    let max_w = cap_w.min(sw - chrome_w).max(320.0);
    let max_h = cap_h.min(sh - chrome_h).max(min_h);
    // The clip at 1:1 plus room for a default-sized frame around it.
    let want_w = clip.width as f32 / scale * 1.15 + 2.0 * STAGE_MARGIN;
    let want_h = clip.height as f32 / scale * 1.15 + 2.0 * STAGE_MARGIN;
    let stage_w = want_w.clamp(STAGE_MIN_W.min(max_w), max_w).round();
    let stage_h = want_h.clamp(min_h, max_h).round();
    Layout {
        width: chrome_w + stage_w,
        height: chrome_h + stage_h,
        stage: (stage_w, stage_h),
    }
}

/// Initial window size for a clip (corrected on the first pass if the
/// window lands on an output with a different scale).
pub fn window_size(clip: &Clip, screen: Option<(i32, i32)>) -> (f32, f32) {
    let l = layout(clip, 1.0, screen);
    (l.width, l.height)
}

/// `0:04.2`: position on the timeline.
fn format_time(seconds: f64) -> String {
    let tenths = (seconds.max(0.0) * 10.0).floor() as u64;
    format!("{}:{:02}.{}", tenths / 600, (tenths / 10) % 60, tenths % 10)
}

/// `1:07`: a wall-clock span.
fn format_span(seconds: f64) -> String {
    let s = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// The format an export would use: the chosen one if this machine can
/// write it, GIF otherwise.
fn effective_format(cfg: &Config, tools: &Tools) -> Format {
    if tools.available(cfg.format) {
        cfg.format
    } else {
        Format::Gif
    }
}

impl Editor {
    pub fn new(
        id: SurfaceId,
        clip: Arc<Clip>,
        wake: Arc<dyn Fn() + Send + Sync>,
        frame: FrameStyle,
    ) -> Editor {
        let player = Player::new(clip.clone(), wake.clone());
        let edit = Edit::new(clip.duration, frame);
        Editor {
            id,
            mem: Memory::default(),
            s: State {
                history: History {
                    undo: Vec::new(),
                    redo: Vec::new(),
                    committed: edit.clone(),
                },
                edit,
                clip,
                player,
                swatches: None,
                wake,
                pos: 0.0,
                // Start playing: the first thing you want after recording
                // is to see what you got.
                playing: true,
                tab: Tab::Background,
                panel: Panel::Edit,
                selected: None,
                zone_style: ZoneStyle::Blur,
                crop_shape: Aspect::Auto,
                drag: None,
                grab_dx: 0.0,
                confirm_close: false,
                export: ExportState::Idle,
                saved: false,
                saved_path: None,
            },
        }
    }

    /// Collect finished previews, thumbnails and swatches. Returns whether
    /// the window has something new to show.
    pub fn poll(&mut self) -> bool {
        let swatches = self.s.swatches.as_mut().is_some_and(|s| s.poll());
        self.s.player.poll() || swatches
    }

    pub fn is_playing(&self) -> bool {
        self.s.playing
    }

    pub fn saved_path(&self) -> Option<&Path> {
        self.s.saved_path.as_deref()
    }

    pub fn clip(&self) -> &Arc<Clip> {
        &self.s.clip
    }

    pub fn edit(&self) -> &Edit {
        &self.s.edit
    }

    pub fn is_exporting(&self) -> bool {
        matches!(self.s.export, ExportState::Running { .. })
    }

    /// Hand the editor a running export to show.
    pub fn begin_export(&mut self, job: Job, format: Format, now: f64) {
        self.s.export = ExportState::Running {
            job,
            format,
            started: now,
            phase: Phase::Starting,
            done: 0,
            total: 0,
            bytes: 0,
        };
        self.s.drag = None;
    }

    pub fn cancel_export(&mut self) {
        if let ExportState::Running { job, .. } = &self.s.export {
            job.cancel();
        }
    }

    /// Stop an export for good and wait for it to tidy up: used when the
    /// editor is going away and nobody will be there to hear it finish.
    pub fn abort_export(&mut self) {
        if let ExportState::Running { job, .. } =
            std::mem::replace(&mut self.s.export, ExportState::Idle)
        {
            job.finish();
        }
    }

    pub fn on_export(&mut self, progress: Progress) {
        let ExportState::Running {
            phase,
            done,
            total,
            bytes,
            ..
        } = &mut self.s.export
        else {
            return;
        };
        match progress {
            Progress::Running {
                phase: p,
                done: d,
                total: t,
                bytes: b,
            } => {
                (*phase, *done, *total) = (p, d, t);
                // Sizes arrive in bursts; never show one going backwards.
                *bytes = (*bytes).max(b);
            }
            Progress::Done {
                path,
                bytes,
                seconds,
                size,
                ..
            } => {
                let length = self.s.edit.trim.1 - self.s.edit.trim.0;
                self.s.saved = true;
                self.s.saved_path = Some(path.clone());
                self.s.export = ExportState::Done {
                    path,
                    bytes,
                    seconds,
                    size,
                    length,
                    shown: false,
                };
            }
            Progress::Cancelled => self.s.export = ExportState::Idle,
            Progress::Failed(message) => self.s.export = ExportState::Failed(message),
        }
    }
}

impl State {
    fn undo(&mut self) {
        if let Some(previous) = self.history.undo.pop() {
            self.history
                .redo
                .push(std::mem::replace(&mut self.edit, previous.clone()));
            self.history.committed = previous;
            self.after_history();
        }
    }

    fn redo(&mut self) {
        if let Some(next) = self.history.redo.pop() {
            self.history
                .undo
                .push(std::mem::replace(&mut self.edit, next.clone()));
            self.history.committed = next;
            self.after_history();
        }
    }

    fn after_history(&mut self) {
        self.drag = None;
        self.selected = self.selected.filter(|i| *i < self.edit.zones.len());
        // The crop may no longer have the shape it was locked to.
        self.crop_shape = Aspect::Auto;
    }

    /// Fold what changed since the pointer was last up into the history.
    fn commit(&mut self) {
        if self.edit != self.history.committed {
            let before = std::mem::replace(&mut self.history.committed, self.edit.clone());
            self.history.undo.push(before);
            if self.history.undo.len() > 200 {
                self.history.undo.remove(0);
            }
            self.history.redo.clear();
        }
    }

    fn remove_selected(&mut self) {
        if let Some(i) = self.selected.take()
            && i < self.edit.zones.len()
        {
            self.edit.zones.remove(i);
        }
        self.drag = None;
    }
}

/// Where the picture sits on the stage, and how to get between stage
/// coordinates (logical pixels) and source pixels.
struct StageView {
    /// The recording itself on the stage (inside any frame).
    inner: Rect,
    lay: compose::Layout,
    /// Source pixels per logical pixel.
    k: f64,
}

impl StageView {
    fn to_stage(&self, r: PxRect) -> Rect {
        let v = self.lay.visible;
        let at = |px: u32, origin: f32, first: u32| {
            origin + ((px as f64 - first as f64) / self.k) as f32
        };
        let (x0, y0) = (at(r.x, self.inner.x, v.x), at(r.y, self.inner.y, v.y));
        let (x1, y1) = (
            at(r.right(), self.inner.x, v.x),
            at(r.bottom(), self.inner.y, v.y),
        );
        rect(x0, y0, x1 - x0, y1 - y0)
    }

    fn px(&self, stage: f32, origin: f32, first: u32, last: u32) -> u32 {
        let v = first as f64 + ((stage - origin) as f64 * self.k).round();
        v.clamp(first as f64, last as f64) as u32
    }

    /// The source rectangle under a stage rectangle, kept to what is shown.
    fn to_source(&self, r: Rect) -> PxRect {
        let v = self.lay.visible;
        let x0 = self.px(r.x, self.inner.x, v.x, v.right());
        let y0 = self.px(r.y, self.inner.y, v.y, v.bottom());
        let x1 = self.px(r.right(), self.inner.x, v.x, v.right()).max(x0);
        let y1 = self.px(r.bottom(), self.inner.y, v.y, v.bottom()).max(y0);
        PxRect::new(x0, y0, x1 - x0, y1 - y0)
    }

    /// `from` moved so its corner is under `r`'s, its size untouched (a
    /// move must never change the size by a rounding pixel).
    fn moved(&self, from: PxRect, r: Rect) -> PxRect {
        let v = self.lay.visible;
        let x = self.px(
            r.x,
            self.inner.x,
            v.x,
            v.right().saturating_sub(from.w).max(v.x),
        );
        let y = self.px(
            r.y,
            self.inner.y,
            v.y,
            v.bottom().saturating_sub(from.h).max(v.y),
        );
        PxRect::new(x, y, from.w, from.h)
    }
}

thread_local! {
    /// Where a pass spends its time, summed between trace lines.
    static PROFILE: std::cell::RefCell<(u32, [u128; 5])> = const { std::cell::RefCell::new((0, [0; 5])) };
}

pub(super) fn frame(app: &mut App, frame: &mut Frame) {
    let App {
        fonts,
        editor,
        cfg,
        actions,
        output,
        tools,
        ..
    } = app;
    let Some(Editor { mem, s, .. }) = editor.as_mut() else {
        return;
    };
    let scale = frame.scale;
    let lay = layout(&s.clip, scale, output.as_ref().map(|o| o.size));
    let mut env = Env {
        cfg,
        actions,
        tools,
    };

    s.player.poll();
    let swatch_px = (SWATCH * scale).round() as u32;
    if s.swatches
        .as_ref()
        .is_none_or(|w| w.size() != (swatch_px, swatch_px))
    {
        s.swatches = Some(Swatches::new((swatch_px, swatch_px), s.wake.clone()));
    }
    if let Some(w) = &mut s.swatches {
        w.poll();
    }

    // Advance the playhead, looping inside the trimmed range.
    let trim = s.edit.trim;
    let last = (trim.1 - 1e-4).max(trim.0);
    if s.playing {
        s.pos += frame.input.dt as f64;
        if s.pos >= trim.1 || s.pos < trim.0 {
            s.pos = trim.0 + (s.pos - trim.0).rem_euclid((trim.1 - trim.0).max(1e-3));
        }
    } else {
        s.pos = s.pos.clamp(trim.0, last);
    }

    let mut content = rect(PAD, TOP, lay.width - 2.0 * PAD, lay.height - TOP - PAD);
    let header_rect = content.cut_top(HEADER_H);
    content.cut_top(theme::S3);
    let inspector_rect = content.cut_right(INSPECTOR_W);
    content.cut_right(GAP);
    let stage_rect = content.cut_top(lay.stage.1);
    content.cut_top(theme::S3);
    let transport_rect = content.cut_top(TRANSPORT_H);
    content.cut_top(theme::S2);
    let timeline_rect = content.cut_top(TIMELINE_H);

    let t0 = std::time::Instant::now();
    let mut ui = Ui::new(frame, fonts, mem);
    let panel = ui.bounds();
    // The two wells never change, so they are part of the kept backdrop
    // instead of being filled again on every pass.
    ui.panel_with(
        panel,
        theme::R_WINDOW,
        digest(&(lay.width.to_bits(), lay.height.to_bits())),
        |canvas| {
            canvas.fill_rrect(stage_rect, theme::R_LG, theme::BG_WELL);
            canvas.fill_rrect(timeline_rect, theme::R_MD, theme::BG_WELL);
        },
    );

    // During playback only the picture, the clock and the playhead move.
    // The header and the inspector are kept as pixels until something they
    // show changes or the pointer goes to them.
    let t1 = std::time::Instant::now();
    let key = digest(&(
        s.confirm_close,
        s.history.undo.is_empty(),
        s.history.redo.is_empty(),
    ));
    ui.cached(id("ed.header"), header_rect, key, |ui| {
        header(ui, s, &mut env, header_rect)
    });
    let t2 = std::time::Instant::now();
    stage(&mut ui, s, stage_rect);
    let t3 = std::time::Instant::now();
    transport(&mut ui, s, transport_rect);
    let axis_w = timeline(&mut ui, s, timeline_rect);
    let t4 = std::time::Instant::now();
    if matches!(s.export, ExportState::Running { .. }) {
        // Changes by the moment; nothing to keep.
        inspector(&mut ui, s, &mut env, inspector_rect);
    } else {
        let key = inspector_key(s, &env);
        // A little wider than the column: a panel's back arrow hangs into
        // the gutter.
        let area = inspector_rect.outset(theme::S2);
        ui.cached(id("ed.inspector"), area, key, |ui| {
            inspector(ui, s, &mut env, inspector_rect)
        });
    }
    let t5 = std::time::Instant::now();
    keyboard(&mut ui, s, &mut env);
    if crate::tracing() && !ui.canvas.is_null() {
        let us = |a: std::time::Instant, b: std::time::Instant| (b - a).as_micros();
        PROFILE.with(|p| {
            let mut p = p.borrow_mut();
            p.0 += 1;
            for (slot, d) in
                p.1.iter_mut()
                    .zip([us(t0, t1), us(t1, t2), us(t2, t3), us(t3, t4), us(t4, t5)])
            {
                *slot += d;
            }
            if p.0 == 120 {
                let n = p.0 as u128;
                crate::trace!(
                    "editor pass (us): panel {} header {} stage {} timeline {} inspector {}",
                    p.1[0] / n,
                    p.1[1] / n,
                    p.1[2] / n,
                    p.1[3] / n,
                    p.1[4] / n
                );
                *p = (0, [0; 5]);
            }
        });
    }

    if ui.input.down & BTN_LEFT == 0 {
        // The pointer is up: whatever was being dragged has landed.
        s.commit();
        if env.cfg.frame != s.edit.frame {
            // The look carries over to the next recording.
            env.cfg.frame = s.edit.frame;
        }
    }

    ui.draw_tooltip(panel.inset(theme::S1));
    if s.playing {
        // Wake for whichever comes first: the next captured frame, or the
        // playhead having moved one device pixel. A long, still clip then
        // costs a few passes a second instead of one per display frame.
        let index = s.clip.index_at(s.pos);
        let next_frame = s
            .clip
            .frames
            .get(index + 1)
            .map_or(s.edit.trim.1, |f| f.pts)
            - s.pos;
        let pixel = s.clip.duration / (axis_w * scale).max(1.0) as f64;
        let wait = next_frame.min(pixel).min(0.25);
        // Anything quicker than a display frame is simply "next frame".
        ui.request_repaint(if wait <= 1.0 / 60.0 { 0.0 } else { wait as f32 });
    }
    if matches!(s.export, ExportState::Running { .. }) {
        // Keeps the elapsed time ticking between progress reports.
        ui.request_repaint(0.25);
    }
    let start_move = ui.input.pressed & BTN_LEFT != 0 && !ui.press_consumed();
    let (cursor, repaint) = ui.finish();
    frame.out.cursor = cursor;
    frame.out.repaint_in = repaint;
    frame.out.start_move = start_move;
    frame.out.resize = Some((lay.width as u32, lay.height as u32));
}

// --- Header ----------------------------------------------------------------------

fn header(ui: &mut Ui, s: &mut State, env: &mut Env, mut r: Rect) {
    let close = r.cut_right(theme::H_MD);
    if s.confirm_close {
        // Closing would lose an unsaved recording: ask, in place.
        r.cut_right(theme::S2);
        let discard = r.cut_right(84.0).vcenter(theme::H_SM);
        r.cut_right(theme::S1);
        let keep = r.cut_right(60.0).vcenter(theme::H_SM);
        r.cut_right(theme::S3);
        ui.label(
            r,
            "Discard this recording?",
            theme::LABEL,
            theme::TEXT_SECONDARY,
            Align::Right,
        );
        if ui
            .button(id("ed.keep"), keep, ButtonKind::Ghost, None, "Keep", true)
            .clicked
        {
            s.confirm_close = false;
        }
        if ui
            .button(
                id("ed.discard"),
                discard,
                ButtonKind::Secondary,
                Some(Icon::Trash),
                "Discard",
                true,
            )
            .clicked
        {
            env.actions.push(Action::CloseEditor);
        }
    } else {
        r.cut_right(theme::S2);
        let redo = r.cut_right(theme::H_MD);
        let undo = r.cut_right(theme::H_MD);
        let can_undo = !s.history.undo.is_empty();
        let can_redo = !s.history.redo.is_empty();
        if ui
            .icon_button_tinted(
                id("ed.undo"),
                undo,
                Icon::Undo,
                "Undo  (Ctrl+Z)",
                None,
                can_undo,
            )
            .clicked
        {
            s.undo();
        }
        if ui
            .icon_button_tinted(
                id("ed.redo"),
                redo,
                Icon::Redo,
                "Redo  (Ctrl+Shift+Z)",
                None,
                can_redo,
            )
            .clicked
        {
            s.redo();
        }

        let title_w = ui.label(r, "Recording", theme::TITLE, theme::TEXT, Align::Left);
        r.cut_left(title_w + theme::S4);
        // Facts about the recording, set apart by space alone. They sit on
        // the title's baseline rather than its centre.
        let meta = r.translate(0.0, 1.0);
        let size = format!("{} × {}", s.clip.width, s.clip.height);
        let size_w = ui.label(
            meta,
            &size,
            theme::LABEL_NUM,
            theme::TEXT_TERTIARY,
            Align::Left,
        );
        let mut rest = meta;
        rest.cut_left(size_w + theme::S4);
        ui.label(
            rest,
            &format_time(s.clip.duration),
            theme::LABEL_NUM,
            theme::TEXT_TERTIARY,
            Align::Left,
        );
    }
    if ui
        .icon_button(id("ed.close"), close, Icon::Close, "Close")
        .clicked
    {
        request_close(s, env);
    }
}

fn request_close(s: &mut State, env: &mut Env) {
    if s.confirm_close {
        s.confirm_close = false;
    } else if s.saved {
        env.actions.push(Action::CloseEditor);
    } else {
        s.confirm_close = true;
    }
}

// --- Stage -----------------------------------------------------------------------

fn stage(ui: &mut Ui, s: &mut State, well: Rect) {
    let scale = ui.scale;

    // Tools belong to the editing tabs; during an export the stage only
    // plays.
    let editing = matches!(s.export, ExportState::Idle) && s.panel == Panel::Edit;
    let tool = if editing { s.tab } else { Tab::Background };

    // The stage shows the finished picture, except while cropping, when it
    // shows everything there is to crop.
    let view_edit = if tool == Tab::Crop {
        Edit {
            crop: None,
            frame: FrameStyle {
                background: 0,
                ..s.edit.frame
            },
            ..s.edit.clone()
        }
    } else {
        s.edit.clone()
    };
    let fit_box = well.inset(STAGE_MARGIN);
    let fit = (
        (fit_box.w * scale).round() as u32,
        (fit_box.h * scale).round() as u32,
    );
    let source = (s.clip.width, s.clip.height);
    let lay = compose::layout(
        source,
        &view_edit,
        Target::Fit {
            max_w: fit.0,
            max_h: fit.1,
        },
        false,
    );
    // Whole device pixels, so the blit lands exactly where the tools think.
    let snap = |v: f32| (v * scale).round() / scale;
    let centred = |w: u32, h: u32| {
        let (w, h) = (w as f32 / scale, h as f32 / scale);
        rect(
            snap(well.x + (well.w - w) / 2.0),
            snap(well.y + (well.h - h) / 2.0),
            w,
            h,
        )
    };
    let picture = centred(lay.out.0, lay.out.1);
    let view = StageView {
        inner: rect(
            picture.x + lay.inner.0 as f32 / scale,
            picture.y + lay.inner.1 as f32 / scale,
            lay.inner.2 as f32 / scale,
            lay.inner.3 as f32 / scale,
        ),
        lay,
        k: scale as f64 / lay.scale,
    };

    s.player.request(s.clip.index_at(s.pos), &view_edit, fit);
    if let Some(image) = s.player.preview() {
        // The picture on hand can be a moment old and another size (a
        // slider is moving); centre whatever it is.
        let at = centred(image.width, image.height);
        // (The margin keeps it clear of the well's rounded corners.)
        ui.canvas.set_clip(Some(well.inset(STAGE_MARGIN)));
        ui.canvas
            .blit(&image.data, image.width, image.height, pt(at.x, at.y));
        ui.canvas.set_clip(None);
    }
    if view_edit.frame.is_plain() {
        // A bare recording has no edge of its own against the backdrop.
        ui.canvas
            .stroke_rrect(view.inner.outset(1.0), 0.0, 1.0, theme::HAIRLINE);
    }

    let resp = ui.interact(id("ed.stage"), well);
    match tool {
        Tab::Background => {
            if resp.clicked {
                s.playing = !s.playing;
            }
        }
        Tab::Blur => blur_tool(ui, s, &view, resp),
        Tab::Crop => crop_tool(ui, s, &view, resp),
    }
}

/// The square knob on a selection's corner or edge.
fn draw_handle(ui: &mut Ui, at: Point) {
    let r = Rect::from_center(at, 9.0, 9.0).round();
    ui.canvas
        .fill_rrect(r.outset(1.0), 3.0, Color::rgba(0, 0, 0, 110));
    ui.canvas.fill_rrect(r, 2.0, neutral::N50);
}

/// The selected redaction's handle under `p`, if any.
fn zone_handle_at(
    rects: &[Rect],
    selected: Option<usize>,
    p: Point,
) -> Option<(usize, Handle, Rect)> {
    let index = selected?;
    let r = *rects.get(index)?;
    selector::hit_handle(r, p).map(|handle| (index, handle, r))
}

/// The topmost redaction under `p`.
fn zone_body_at(rects: &[Rect], p: Point) -> Option<usize> {
    (0..rects.len()).rev().find(|i| rects[*i].contains(p))
}

fn blur_tool(ui: &mut Ui, s: &mut State, view: &StageView, resp: Response) {
    let bounds = view.inner;
    // Each redaction where it shows on the stage.
    let on_stage = |zones: &[Zone]| -> Vec<Rect> {
        zones
            .iter()
            .map(|z| view.to_stage(z.rect).intersect(&bounds))
            .collect()
    };
    let rects = on_stage(&s.edit.zones);

    if resp.pressed {
        let p = ui.press_origin();
        // Placing something precisely wants a still picture.
        s.playing = false;
        if let Some((index, handle, start)) = zone_handle_at(&rects, s.selected, p) {
            s.drag = Some(StageDrag::Zone {
                index,
                drag: Drag::Resize {
                    handle,
                    start,
                    origin: p,
                },
            });
        } else if let Some(index) = zone_body_at(&rects, p) {
            let r = rects[index];
            s.selected = Some(index);
            s.zone_style = s.edit.zones[index].style;
            let drag = Drag::Move {
                grab: pt(p.x - r.x, p.y - r.y),
                size: (r.w, r.h),
            };
            s.drag = Some(StageDrag::Zone { index, drag });
        } else {
            s.selected = None;
            s.drag = bounds.contains(p).then_some(StageDrag::NewZone {
                anchor: p,
                index: None,
            });
        }
    }
    if resp.held
        && let Some(p) = ui.pointer()
    {
        match s.drag {
            Some(StageDrag::Zone { index, drag }) => {
                if let Some(zone) = s.edit.zones.get_mut(index) {
                    let r = selector::apply_drag(drag, p, bounds);
                    zone.rect = match drag {
                        Drag::Move { .. } => view.moved(zone.rect, r),
                        _ => view.to_source(r),
                    };
                }
            }
            Some(StageDrag::NewZone { anchor, index }) => {
                let r = selector::apply_drag(Drag::New { anchor }, p, bounds);
                match index {
                    Some(i) => {
                        if let Some(zone) = s.edit.zones.get_mut(i) {
                            zone.rect = view.to_source(r);
                        }
                    }
                    None if selector::is_valid(r) => {
                        s.edit.zones.push(Zone {
                            rect: view.to_source(r),
                            style: s.zone_style,
                        });
                        let i = s.edit.zones.len() - 1;
                        s.selected = Some(i);
                        s.drag = Some(StageDrag::NewZone {
                            anchor,
                            index: Some(i),
                        });
                    }
                    None => {}
                }
            }
            _ => {}
        }
    }
    if resp.released {
        if let Some(StageDrag::NewZone { index: Some(i), .. }) = s.drag
            && s.edit
                .zones
                .get(i)
                .is_some_and(|z| z.rect.w < MIN_ZONE || z.rect.h < MIN_ZONE)
        {
            // Let go while still a sliver: that was not meant.
            s.edit.zones.remove(i);
            s.selected = None;
        }
        s.drag = None;
    }

    // Pointer shape says what a press would do.
    let rects = on_stage(&s.edit.zones);
    let cursor = match s.drag {
        Some(StageDrag::Zone {
            drag: Drag::Resize { handle, .. },
            ..
        }) => Some(handle.cursor()),
        Some(StageDrag::Zone { .. }) => Some(CursorIcon::Move),
        Some(StageDrag::NewZone { .. }) => Some(CursorIcon::Crosshair),
        _ => ui.pointer().filter(|_| resp.hovered).and_then(|p| {
            if let Some((_, handle, _)) = zone_handle_at(&rects, s.selected, p) {
                Some(handle.cursor())
            } else if zone_body_at(&rects, p).is_some() {
                Some(CursorIcon::Move)
            } else {
                bounds.contains(p).then_some(CursorIcon::Crosshair)
            }
        }),
    };
    if let Some(cursor) = cursor {
        ui.set_cursor(cursor);
    }

    // Outlines, so hidden areas can be found again; the selected one gets
    // the accent and its handles.
    for (i, r) in rects.into_iter().enumerate() {
        if r.is_empty() {
            continue;
        }
        if s.selected == Some(i) {
            ui.canvas
                .stroke_rrect(r.outset(2.0), 0.0, 2.0, theme::ACCENT);
            for handle in HANDLES {
                // On a small area the edge handles would crowd the corners.
                let edge = matches!(handle, Handle::N | Handle::S | Handle::E | Handle::W);
                let along = if matches!(handle, Handle::N | Handle::S) {
                    r.w
                } else {
                    r.h
                };
                if !edge || along >= 48.0 {
                    draw_handle(ui, handle.position(r));
                }
            }
        } else {
            ui.canvas
                .stroke_rrect(r.outset(1.0), 0.0, 1.0, Color::rgba(0, 0, 0, 90));
            ui.canvas
                .stroke_rrect(r, 0.0, 1.0, Color::rgba(255, 255, 255, 150));
        }
    }
}

fn crop_tool(ui: &mut Ui, s: &mut State, view: &StageView, resp: Response) {
    let bounds = view.inner;
    let full = PxRect::new(0, 0, s.clip.width, s.clip.height);
    let current = s.edit.visible((full.w, full.h));
    let on_stage = view.to_stage(current);
    let ratio = s.crop_shape.ratio().map(|r| r as f32);

    if resp.pressed {
        let p = ui.press_origin();
        s.playing = false;
        let drag = match selector::begin_drag(Some(on_stage), p) {
            // With nothing cropped yet there is nothing to move: a drag
            // inside the picture draws a crop.
            Drag::Move { .. } if s.edit.crop.is_none() => Drag::New { anchor: p },
            other => other,
        };
        s.drag = Some(StageDrag::Crop { drag });
    }
    if resp.held
        && let Some(p) = ui.pointer()
        && let Some(StageDrag::Crop { drag }) = s.drag
    {
        let r = match ratio {
            Some(k) => selector::apply_drag_ratio(drag, p, bounds, k),
            None => selector::apply_drag(drag, p, bounds),
        };
        // A new crop replaces the old one only once it is big enough to be
        // one, so a stray click changes nothing.
        if !matches!(drag, Drag::New { .. }) || selector::is_valid(r) {
            let px = match drag {
                Drag::Move { .. } => view.moved(current, r),
                _ => view.to_source(r),
            };
            s.edit.crop = (px != full && px.w > 0 && px.h > 0).then_some(px);
        }
    }
    if resp.released {
        s.drag = None;
    }

    let dragging = matches!(s.drag, Some(StageDrag::Crop { .. }));
    let cursor = match s.drag {
        Some(StageDrag::Crop {
            drag: Drag::Resize { handle, .. },
        }) => Some(handle.cursor()),
        Some(StageDrag::Crop {
            drag: Drag::Move { .. },
        }) => Some(CursorIcon::Move),
        Some(StageDrag::Crop { .. }) => Some(CursorIcon::Crosshair),
        _ => ui.pointer().filter(|_| resp.hovered).and_then(|p| {
            if let Some(handle) = selector::hit_handle(on_stage, p) {
                Some(handle.cursor())
            } else if s.edit.crop.is_some() && on_stage.contains(p) {
                Some(CursorIcon::Move)
            } else {
                bounds.contains(p).then_some(CursorIcon::Crosshair)
            }
        }),
    };
    if let Some(cursor) = cursor {
        ui.set_cursor(cursor);
    }

    // Shade what will be cut away.
    let c = view
        .to_stage(s.edit.visible((full.w, full.h)))
        .intersect(&bounds)
        .round();
    let shade = Color::rgba(0, 0, 0, 150);
    ui.canvas.fill_rect(
        rect(bounds.x, bounds.y, bounds.w, (c.y - bounds.y).max(0.0)),
        shade,
    );
    ui.canvas.fill_rect(
        rect(
            bounds.x,
            c.bottom(),
            bounds.w,
            (bounds.bottom() - c.bottom()).max(0.0),
        ),
        shade,
    );
    ui.canvas
        .fill_rect(rect(bounds.x, c.y, (c.x - bounds.x).max(0.0), c.h), shade);
    ui.canvas.fill_rect(
        rect(c.right(), c.y, (bounds.right() - c.right()).max(0.0), c.h),
        shade,
    );

    // Rule-of-thirds guides while the crop is being shaped.
    let guides = ui.animate_bool(id("ed.crop.guides"), dragging, theme::T_BASE);
    if guides > 0.0 {
        let line = Color::rgba(255, 255, 255, 70).fade(guides);
        for i in 1..3 {
            let x = (c.x + c.w * i as f32 / 3.0).round();
            let y = (c.y + c.h * i as f32 / 3.0).round();
            ui.canvas.fill_rect(rect(x, c.y, 1.0, c.h), line);
            ui.canvas.fill_rect(rect(c.x, y, c.w, 1.0), line);
        }
    }
    ui.canvas
        .stroke_rrect(c.outset(1.0), 0.0, 1.0, Color::rgba(0, 0, 0, 90));
    ui.canvas
        .stroke_rrect(c, 0.0, 1.0, Color::rgba(255, 255, 255, 230));

    // Corner brackets and edge bars: the parts you grab.
    let (thick, arm) = (3.0, 14.0f32.min(c.w / 3.0).min(c.h / 3.0));
    let white = neutral::N50;
    for (x, y, sx, sy) in [
        (c.x, c.y, 1.0, 1.0),
        (c.right(), c.y, -1.0, 1.0),
        (c.right(), c.bottom(), -1.0, -1.0),
        (c.x, c.bottom(), 1.0, -1.0),
    ] {
        // Drawn just outside the picture so they cover none of it.
        let (ox, oy) = (x - sx * thick, y - sy * thick);
        ui.canvas.fill_rect(
            Rect::from_points(pt(ox, oy), pt(ox + sx * (arm + thick), oy + sy * thick)),
            white,
        );
        ui.canvas.fill_rect(
            Rect::from_points(pt(ox, oy), pt(ox + sx * thick, oy + sy * (arm + thick))),
            white,
        );
    }
    if c.w >= 64.0 {
        for y in [c.y - thick, c.bottom()] {
            ui.canvas
                .fill_rect(rect(c.cx() - 9.0, y, 18.0, thick), white);
        }
    }
    if c.h >= 64.0 {
        for x in [c.x - thick, c.right()] {
            ui.canvas
                .fill_rect(rect(x, c.cy() - 9.0, thick, 18.0), white);
        }
    }
}

// --- Transport and timeline ------------------------------------------------------

fn transport(ui: &mut Ui, s: &mut State, mut r: Rect) {
    let play = r.cut_left(theme::H_MD);
    r.cut_left(theme::S2);
    let (icon, tip) = if s.playing {
        (Icon::Pause, "Pause  (Space)")
    } else {
        (Icon::Play, "Play  (Space)")
    };
    if ui.icon_button(id("ed.play"), play, icon, tip).clicked {
        s.playing = !s.playing;
    }
    let trim = s.edit.trim;
    let clock = format!(
        "{} / {}",
        format_time(s.pos - trim.0),
        format_time(trim.1 - trim.0)
    );
    ui.label(r, &clock, theme::BODY_NUM, theme::TEXT, Align::Left);
    let duration = s.clip.duration;
    if trim.0 > 1e-6 || trim.1 < duration - 1e-6 {
        let reset = r.cut_right(theme::H_MD);
        r.cut_right(theme::S1);
        let note = format!("Trimmed from {}", format_time(duration));
        ui.label(
            r,
            &note,
            theme::LABEL_NUM,
            theme::TEXT_TERTIARY,
            Align::Right,
        );
        if ui
            .icon_button(id("ed.reset"), reset, Icon::Reset, "Reset trim")
            .clicked
        {
            s.edit.trim = (0.0, duration);
        }
    }
}

/// Draws the trim timeline; returns the width of its time axis.
fn timeline(ui: &mut Ui, s: &mut State, track: Rect) -> f32 {
    let duration = s.clip.duration;
    // Time runs across `axis`; the handles hang off either end of it.
    let axis = track.inset_xy(HANDLE_W, 0.0);

    // The strip changes far less often than the playhead crosses it.
    let loaded = s.player.thumbs().iter().filter(|t| t.is_some()).count();
    let key = digest(&(
        s.edit.trim.0.to_bits(),
        s.edit.trim.1.to_bits(),
        loaded,
        s.player.thumbs().len(),
    ));
    ui.cached(id("ed.timeline"), track, key, |ui| {
        timeline_strip(ui, s, track, axis)
    });

    // Playhead.
    let x_play = (axis.x + (s.pos / duration.max(1e-6)) as f32 * axis.w).round();
    ui.canvas.fill_rrect(
        rect(x_play - 2.5, track.y - 3.0, 5.0, track.h + 6.0),
        2.5,
        Color::rgba(0, 0, 0, 120),
    );
    ui.canvas.fill_rrect(
        rect(x_play - 1.5, track.y - 2.0, 3.0, track.h + 4.0),
        1.5,
        neutral::N50,
    );
    axis.w
}

/// The timeline without its playhead: thumbnails, the trim frame, and the
/// dragging of both trim handles and the playhead.
fn timeline_strip(ui: &mut Ui, s: &mut State, track: Rect, axis: Rect) {
    let scale = ui.scale;
    let duration = s.clip.duration;
    let to_x = |t: f64| axis.x + (t / duration.max(1e-6)) as f32 * axis.w;
    let to_t = |x: f32| (((x - axis.x) / axis.w.max(1.0)) as f64 * duration).clamp(0.0, duration);
    let min_trim = MIN_TRIM.min(duration);

    let trim = &mut s.edit.trim;
    let x_in = to_x(trim.0);
    let x_out = to_x(trim.1);
    let in_zone = rect(x_in - HANDLE_W - 3.0, track.y, HANDLE_W + 6.0, track.h);
    let out_zone = rect(x_out - 3.0, track.y, HANDLE_W + 6.0, track.h);
    let r_in = ui.interact(id("ed.in"), in_zone);
    let r_out = ui.interact(id("ed.out"), out_zone);
    let r_scrub = ui.interact(id("ed.scrub"), track);
    if r_in.pressed {
        s.grab_dx = ui.press_origin().x - x_in;
    }
    if r_out.pressed {
        s.grab_dx = ui.press_origin().x - x_out;
    }
    if let Some(p) = ui.pointer() {
        if r_in.held {
            trim.0 = to_t(p.x - s.grab_dx).min(trim.1 - min_trim).max(0.0);
            // Show the frame the export will begin on.
            s.pos = trim.0;
            s.playing = false;
        } else if r_out.held {
            trim.1 = to_t(p.x - s.grab_dx).max(trim.0 + min_trim).min(duration);
            s.pos = (trim.1 - 1e-4).max(trim.0);
            s.playing = false;
        } else if r_scrub.held {
            s.pos = to_t(p.x).clamp(trim.0, (trim.1 - 1e-4).max(trim.0));
            s.playing = false;
        }
    }
    if r_in.hovered || r_in.held || r_out.hovered || r_out.held {
        ui.set_cursor(CursorIcon::EwResize);
    }
    let trim = s.edit.trim;
    let (x_in, x_out) = (to_x(trim.0), to_x(trim.1));

    // Thumbnails, and the dimmed parts outside the trim. (The track's own
    // backdrop is part of the window's.)
    let strip = axis.inset_xy(0.0, 4.0);
    let aspect = s.clip.width as f32 / s.clip.height.max(1) as f32;
    let thumb_w = (strip.h * aspect).round().max(1.0);
    let cell_w = thumb_w.clamp(24.0, 220.0);
    let count = ((strip.w / cell_w).ceil() as usize).clamp(1, 64);
    let thumb_px = (
        (thumb_w * scale).round() as u32,
        (strip.h * scale).round() as u32,
    );
    s.player.ensure_thumbs(count, thumb_px);
    for (i, thumb) in s.player.thumbs().iter().enumerate() {
        let cell = rect(strip.x + i as f32 * cell_w, strip.y, cell_w, strip.h).intersect(&strip);
        let Some(image) = thumb else { continue };
        ui.canvas.set_clip(Some(cell));
        let w = image.width as f32 / scale;
        ui.canvas.blit(
            &image.data,
            image.width,
            image.height,
            pt((cell.x + (cell_w - w) / 2.0).round(), cell.y),
        );
    }
    ui.canvas.set_clip(None);
    let shade = theme::BG_WELL.with_alpha(0.74);
    ui.canvas.fill_rect(
        rect(strip.x, strip.y, (x_in - strip.x).max(0.0), strip.h),
        shade,
    );
    ui.canvas.fill_rect(
        rect(x_out, strip.y, (strip.right() - x_out).max(0.0), strip.h),
        shade,
    );

    // The trim frame: neutral until the range is actually trimmed or touched.
    let trimmed = trim.0 > 1e-6 || trim.1 < duration - 1e-6;
    let engaged = trimmed || r_in.hovered || r_out.hovered || r_in.held || r_out.held;
    let emphasis = ui.animate_bool(id("ed.trim.on"), engaged, theme::T_BASE);
    let frame_color = neutral::N600.mix(theme::ACCENT, emphasis);
    let grip_color = neutral::N200.mix(theme::ON_ACCENT, emphasis);
    let left = rect(x_in - HANDLE_W, track.y, HANDLE_W, track.h);
    let right = rect(x_out, track.y, HANDLE_W, track.h);
    ui.canvas
        .fill_rrect_corners(left, [theme::R_MD, 0.0, 0.0, theme::R_MD], frame_color);
    ui.canvas
        .fill_rrect_corners(right, [0.0, theme::R_MD, theme::R_MD, 0.0], frame_color);
    ui.canvas.fill_rect(
        rect(x_in, track.y, (x_out - x_in).max(0.0), 3.0),
        frame_color,
    );
    ui.canvas.fill_rect(
        rect(x_in, track.bottom() - 3.0, (x_out - x_in).max(0.0), 3.0),
        frame_color,
    );
    for handle in [left, right] {
        ui.canvas
            .fill_rrect(handle.centered(2.0, 16.0), 1.0, grip_color);
    }
}

// --- Inspector -------------------------------------------------------------------

/// A digest of anything hashable, for cache keys.
fn digest(value: &impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut h);
    h.finish()
}

/// Everything the inspector shows, digested: while this stays the same and
/// the pointer is elsewhere, its pixels can be reused.
fn inspector_key(s: &State, env: &Env) -> u64 {
    let export = match &s.export {
        ExportState::Idle => digest(&0u8),
        ExportState::Running { done, .. } => digest(&(1u8, done)),
        ExportState::Done {
            path, bytes, shown, ..
        } => digest(&(2u8, path, bytes, shown)),
        ExportState::Failed(message) => digest(&(3u8, message)),
    };
    digest(&(
        (
            s.tab as u8,
            s.panel as u8,
            s.selected,
            s.zone_style,
            s.crop_shape,
        ),
        (
            s.edit.picture_key(),
            s.edit.trim.0.to_bits(),
            s.edit.trim.1.to_bits(),
        ),
        (
            env.cfg.format,
            env.cfg.export_scale,
            env.cfg.export_fps,
            env.cfg.quality as u8,
        ),
        Format::ALL.map(|f| env.tools.available(f)),
        s.swatches.as_ref().map(|w| w.loaded()),
        export,
    ))
}

fn inspector(ui: &mut Ui, s: &mut State, env: &mut Env, r: Rect) {
    match &s.export {
        ExportState::Running { .. } => progress_panel(ui, s, env, r),
        ExportState::Done { .. } => done_panel(ui, s, env, r),
        ExportState::Failed(_) => failed_panel(ui, s, env, r),
        ExportState::Idle => match s.panel {
            Panel::Edit => edit_panel(ui, s, env, r),
            Panel::ExportOptions => options_panel(ui, s, env, r),
        },
    }
}

/// A small heading above a control.
fn caption(ui: &mut Ui, r: &mut Rect, text: &str) -> Rect {
    let row = r.cut_top(CAPTION_H);
    ui.label(row, text, theme::CAPTION, theme::TEXT_TERTIARY, Align::Left);
    r.cut_top(theme::S2);
    row
}

/// One line of a facts list: name on the left, value on the right.
fn stat(ui: &mut Ui, r: &mut Rect, name: &str, value: &str) {
    let row = r.cut_top(STAT_H);
    let w = ui.label(row, name, theme::LABEL, theme::TEXT_TERTIARY, Align::Left);
    let mut value_rect = row;
    value_rect.cut_left(w + theme::S3);
    ui.label_elided(
        value_rect,
        value,
        theme::LABEL_NUM,
        theme::TEXT,
        Align::Right,
        Elide::Start,
    );
}

/// A segmented control over plain labels.
fn choice(
    ui: &mut Ui,
    sid: Id,
    r: Rect,
    labels: &[&str],
    selected: usize,
    disabled: u32,
) -> Option<usize> {
    let items: Vec<Segment> = labels
        .iter()
        .map(|l| Segment {
            icon: None,
            label: l,
        })
        .collect();
    ui.segmented_masked(sid, r, &items, selected, disabled)
}

fn slider_row(ui: &mut Ui, r: &mut Rect, name: &str, sid: Id, value: &mut f32, enabled: bool) {
    let mut row = r.cut_top(ROW_H);
    let (name_color, value_color) = if enabled {
        (theme::TEXT_SECONDARY, theme::TEXT)
    } else {
        (theme::TEXT_DISABLED, theme::TEXT_DISABLED)
    };
    ui.label(
        row.cut_left(68.0),
        name,
        theme::LABEL,
        name_color,
        Align::Left,
    );
    let readout = row.cut_right(30.0);
    ui.slider(sid, row, value, enabled);
    let percent = format!("{}", (*value * 100.0).round() as u32);
    ui.label(
        readout,
        &percent,
        theme::LABEL_NUM,
        value_color,
        Align::Right,
    );
}

/// A back arrow and a title: the head of a panel that replaced the tabs.
fn panel_head(ui: &mut Ui, r: &mut Rect, sid: Id, title: &str, back_tip: &str) -> bool {
    let mut head = r.cut_top(theme::H_MD);
    r.cut_top(theme::S4);
    let back = head.cut_left(theme::H_MD);
    head.cut_left(theme::S2);
    ui.label(head, title, theme::TITLE, theme::TEXT, Align::Left);
    // Pulled left so the arrow's glyph, not its hit area, meets the margin.
    ui.icon_button(sid, back.translate(-theme::S2, 0.0), Icon::Back, back_tip)
        .clicked
}

fn edit_panel(ui: &mut Ui, s: &mut State, env: &mut Env, mut r: Rect) {
    let mut footer = r.cut_bottom(FOOTER_H);
    r.cut_bottom(theme::S4);

    let tabs = r.cut_top(theme::H_MD);
    r.cut_top(theme::S4);
    let current = Tab::ALL.iter().position(|t| *t == s.tab).unwrap_or(0);
    if let Some(i) = choice(
        ui,
        id("ed.tabs"),
        tabs,
        &["Background", "Blur", "Crop"],
        current,
        0,
    ) {
        s.tab = Tab::ALL[i];
        s.drag = None;
    }
    match s.tab {
        Tab::Background => background_tab(ui, s, r),
        Tab::Blur => blur_tab(ui, s, r),
        Tab::Crop => crop_tab(ui, s, r),
    }

    // What an export would produce, and the button that makes it.
    let format = effective_format(env.cfg, env.tools);
    let (ow, oh) = export::output_size(&s.clip, &s.edit, env.cfg.export_scale, format);
    let summary = footer.cut_top(CAPTION_H);
    footer.cut_top(theme::S2);
    ui.label(
        summary,
        &format!("{ow} × {oh}"),
        theme::CAPTION_NUM,
        theme::TEXT_TERTIARY,
        Align::Left,
    );
    let length = format_time(s.edit.trim.1 - s.edit.trim.0);
    ui.label(
        summary,
        &length,
        theme::CAPTION_NUM,
        theme::TEXT_TERTIARY,
        Align::Right,
    );
    let options = footer.cut_right(theme::H_LG);
    footer.cut_right(theme::S2);
    let label = format!("Export {}", format.label());
    if ui
        .button(
            id("ed.export"),
            footer,
            ButtonKind::Primary,
            Some(Icon::Save),
            &label,
            true,
        )
        .clicked
    {
        env.actions.push(Action::Export);
    }
    let resp = ui.button(
        id("ed.options"),
        options,
        ButtonKind::Secondary,
        Some(Icon::Settings),
        "",
        true,
    );
    ui.tooltip(
        id("ed.options"),
        options,
        resp.hovered,
        "Format, size and quality",
    );
    if resp.clicked {
        s.panel = Panel::ExportOptions;
        s.drag = None;
    }
}

fn background_tab(ui: &mut Ui, s: &mut State, mut r: Rect) {
    caption(ui, &mut r, "Background");
    let cells = CATALOG.len() + 1;
    let rows = cells.div_ceil(SWATCH_COLUMNS);
    let grid = r.cut_top(rows as f32 * SWATCH + (rows - 1) as f32 * theme::S2);
    let step = (r.w - SWATCH) / (SWATCH_COLUMNS - 1) as f32;
    for cell in 0..cells {
        let (column, row) = (cell % SWATCH_COLUMNS, cell / SWATCH_COLUMNS);
        let at = rect(
            (grid.x + column as f32 * step).round(),
            grid.y + row as f32 * (SWATCH + theme::S2),
            SWATCH,
            SWATCH,
        );
        // Cell 0 is "no background"; the rest are the catalog in order.
        let background = cell as u8;
        let (fill, name) = match cell.checked_sub(1) {
            None => (SwatchFill::Empty, "None"),
            Some(i) => match s.swatches.as_ref().and_then(|w| w.get(background)) {
                Some(image) => (
                    SwatchFill::Pixels(&image.data, image.width, image.height),
                    CATALOG[i].name,
                ),
                None => (SwatchFill::Pending, CATALOG[i].name),
            },
        };
        if ui.swatch(
            id_n("ed.bg", cell),
            at,
            fill,
            s.edit.frame.background == background,
            name,
        ) {
            s.edit.frame.background = background;
        }
    }
    r.cut_top(theme::S4);

    // These shape the frame, so they wait for a background to exist.
    let framed = !s.edit.frame.is_plain();
    let frame = &mut s.edit.frame;
    slider_row(
        ui,
        &mut r,
        "Padding",
        id("ed.padding"),
        &mut frame.padding,
        framed,
    );
    slider_row(
        ui,
        &mut r,
        "Corners",
        id("ed.corners"),
        &mut frame.radius,
        framed,
    );
    slider_row(
        ui,
        &mut r,
        "Shadow",
        id("ed.shadow"),
        &mut frame.shadow,
        framed,
    );
    r.cut_top(theme::S4);

    caption(ui, &mut r, "Canvas");
    let labels: Vec<&str> = Aspect::ALL.iter().map(|a| a.label()).collect();
    let current = Aspect::ALL
        .iter()
        .position(|a| *a == frame.aspect)
        .unwrap_or(0);
    let mask = if framed {
        0
    } else {
        (1 << Aspect::ALL.len()) - 1
    };
    if let Some(i) = choice(
        ui,
        id("ed.canvas"),
        r.cut_top(ROW_H),
        &labels,
        current,
        mask,
    ) {
        frame.aspect = Aspect::ALL[i];
    }
}

/// What each way of hiding an area leaves behind.
fn zone_note(style: ZoneStyle) -> &'static str {
    match style {
        ZoneStyle::Blur => "A heavy blur. Colour and rough shape remain, detail does not.",
        ZoneStyle::Pixelate => "Large blocks of colour in place of the detail.",
        ZoneStyle::Solid => "Covers the area completely. Use this for passwords and keys.",
    }
}

fn blur_tab(ui: &mut Ui, s: &mut State, mut r: Rect) {
    let hint = "Drag on the preview to hide an area for the whole recording.";
    let used = ui.paragraph(
        r,
        hint,
        theme::LABEL,
        theme::TEXT_TERTIARY,
        Align::Left,
        18.0,
        3,
    );
    r.cut_top(used + theme::S4);

    caption(ui, &mut r, "Style");
    let labels: Vec<&str> = ZoneStyle::ALL.iter().map(|z| z.label()).collect();
    // The selected area's style, or the one the next area will get.
    let shown = s
        .selected
        .and_then(|i| s.edit.zones.get(i))
        .map_or(s.zone_style, |z| z.style);
    let current = ZoneStyle::ALL.iter().position(|z| *z == shown).unwrap_or(0);
    if let Some(i) = choice(
        ui,
        id("ed.zone.style"),
        r.cut_top(ROW_H),
        &labels,
        current,
        0,
    ) {
        s.zone_style = ZoneStyle::ALL[i];
        if let Some(zone) = s.selected.and_then(|i| s.edit.zones.get_mut(i)) {
            zone.style = s.zone_style;
        }
    }
    r.cut_top(theme::S2);
    let shown = s
        .selected
        .and_then(|i| s.edit.zones.get(i))
        .map_or(s.zone_style, |z| z.style);
    let note = r.cut_top(2.0 * CAPTION_H);
    ui.paragraph(
        note,
        zone_note(shown),
        theme::CAPTION,
        theme::TEXT_TERTIARY,
        Align::Left,
        CAPTION_H,
        2,
    );
    r.cut_top(theme::S3);

    let count = s.edit.zones.len();
    let status = match count {
        0 => "Nothing hidden yet".to_owned(),
        1 => "1 area hidden".to_owned(),
        n => format!("{n} areas hidden"),
    };
    ui.label(
        r.cut_top(STAT_H),
        &status,
        theme::LABEL_NUM,
        theme::TEXT_SECONDARY,
        Align::Left,
    );
    r.cut_top(theme::S2);
    let mut buttons = r.cut_top(theme::H_MD);
    let half = ((buttons.w - theme::S2) / 2.0).floor();
    let remove = buttons.cut_left(half);
    buttons.cut_left(theme::S2);
    let has_selection = s.selected.is_some_and(|i| i < count);
    if ui
        .button(
            id("ed.zone.remove"),
            remove,
            ButtonKind::Secondary,
            Some(Icon::Trash),
            "Remove",
            has_selection,
        )
        .clicked
    {
        s.remove_selected();
    }
    if ui
        .button(
            id("ed.zone.clear"),
            buttons,
            ButtonKind::Secondary,
            None,
            "Remove all",
            count > 0,
        )
        .clicked
    {
        s.edit.zones.clear();
        s.selected = None;
        s.drag = None;
    }
}

fn crop_tab(ui: &mut Ui, s: &mut State, mut r: Rect) {
    let hint = "Drag on the preview to keep part of the picture. Drag the corners to adjust.";
    let used = ui.paragraph(
        r,
        hint,
        theme::LABEL,
        theme::TEXT_TERTIARY,
        Align::Left,
        18.0,
        3,
    );
    r.cut_top(used + theme::S4);

    caption(ui, &mut r, "Shape");
    let labels = ["Free", "16:9", "4:3", "1:1", "9:16"];
    let current = Aspect::ALL
        .iter()
        .position(|a| *a == s.crop_shape)
        .unwrap_or(0);
    let source = (s.clip.width, s.clip.height);
    if let Some(i) = choice(
        ui,
        id("ed.crop.shape"),
        r.cut_top(ROW_H),
        &labels,
        current,
        0,
    ) {
        s.crop_shape = Aspect::ALL[i];
        if let Some(ratio) = s.crop_shape.ratio() {
            // Reshape what is already there, about its centre.
            let now = s.edit.visible(source);
            let fitted = selector::fit_ratio(
                rect(now.x as f32, now.y as f32, now.w as f32, now.h as f32),
                ratio as f32,
            );
            let px = PxRect::new(
                fitted.x as u32,
                fitted.y as u32,
                fitted.w.max(1.0) as u32,
                fitted.h.max(1.0) as u32,
            );
            s.edit.crop = (px != PxRect::new(0, 0, source.0, source.1)).then_some(px);
        }
    }
    r.cut_top(theme::S4);

    let shown = s.edit.visible(source);
    stat(ui, &mut r, "Size", &format!("{} × {}", shown.w, shown.h));
    r.cut_top(theme::S2);
    let reset = r.cut_top(theme::H_MD);
    if ui
        .button(
            id("ed.crop.reset"),
            reset,
            ButtonKind::Secondary,
            Some(Icon::Reset),
            "Reset crop",
            s.edit.crop.is_some(),
        )
        .clicked
    {
        s.edit.crop = None;
        s.crop_shape = Aspect::Auto;
        s.drag = None;
    }
}

/// One sentence on what each format is for.
fn format_note(format: Format) -> &'static str {
    match format {
        Format::Gif => "Plays anywhere an image does, even in email. The largest files.",
        Format::Mp4 => "Small and sharp. The safe choice for social posts and chat.",
        Format::Webm => "Small files in an open format. Good on the web.",
        Format::Webp => "An animated image in full colour, far smaller than a GIF.",
    }
}

fn options_panel(ui: &mut Ui, s: &mut State, env: &mut Env, mut r: Rect) {
    let mut footer = r.cut_bottom(theme::H_LG);
    r.cut_bottom(theme::S4);
    if panel_head(
        ui,
        &mut r,
        id("ed.options.back"),
        "Export",
        "Back to editing",
    ) {
        s.panel = Panel::Edit;
    }

    // Format. Video needs an encoder from the system; say so where it is
    // missing rather than failing later.
    caption(ui, &mut r, "Format");
    let formats = r.cut_top(ROW_H);
    let labels: Vec<&str> = Format::ALL.iter().map(|f| f.label()).collect();
    let mut missing = 0u32;
    for (i, f) in Format::ALL.iter().enumerate() {
        if !env.tools.available(*f) {
            missing |= 1 << i;
            let cell = segment_rect(formats, Format::ALL.len(), i);
            let hovered = ui.pointer().is_some_and(|p| cell.contains(p));
            ui.tooltip(
                id_n("ed.format.tip", i),
                cell,
                hovered,
                "Needs ffmpeg installed",
            );
        }
    }
    let format = effective_format(env.cfg, env.tools);
    let current = Format::ALL.iter().position(|f| *f == format).unwrap_or(0);
    if let Some(i) = choice(ui, id("ed.format"), formats, &labels, current, missing) {
        env.cfg.format = Format::ALL[i];
    }
    r.cut_top(theme::S2);
    let note = r.cut_top(2.0 * CAPTION_H);
    ui.paragraph(
        note,
        format_note(format),
        theme::CAPTION,
        theme::TEXT_TERTIARY,
        Align::Left,
        CAPTION_H,
        2,
    );
    r.cut_top(theme::S3);

    let (ow, oh) = export::output_size(&s.clip, &s.edit, env.cfg.export_scale, format);
    let size_caption = caption(ui, &mut r, "Size");
    ui.label(
        size_caption,
        &format!("{ow} × {oh}"),
        theme::CAPTION_NUM,
        theme::TEXT_SECONDARY,
        Align::Right,
    );
    let labels: Vec<String> = SCALE_CHOICES.iter().map(|p| format!("{p}%")).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = SCALE_CHOICES
        .iter()
        .position(|p| *p == env.cfg.export_scale)
        .unwrap_or(0);
    if let Some(i) = choice(ui, id("ed.size"), r.cut_top(ROW_H), &labels, current, 0) {
        env.cfg.export_scale = SCALE_CHOICES[i];
    }
    r.cut_top(theme::S3);

    caption(ui, &mut r, "Frames per second");
    let labels: Vec<String> = EXPORT_FPS_CHOICES.iter().map(|f| f.to_string()).collect();
    let labels: Vec<&str> = labels.iter().map(String::as_str).collect();
    let current = EXPORT_FPS_CHOICES
        .iter()
        .position(|f| *f == env.cfg.export_fps)
        .unwrap_or(0);
    if let Some(i) = choice(ui, id("ed.fps"), r.cut_top(ROW_H), &labels, current, 0) {
        env.cfg.export_fps = EXPORT_FPS_CHOICES[i];
    }
    r.cut_top(theme::S3);

    caption(ui, &mut r, "Quality");
    let labels: Vec<&str> = Quality::ALL.iter().map(|q| q.label()).collect();
    let current = Quality::ALL
        .iter()
        .position(|q| *q == env.cfg.quality)
        .unwrap_or(1);
    if let Some(i) = choice(ui, id("ed.quality"), r.cut_top(ROW_H), &labels, current, 0) {
        env.cfg.quality = Quality::ALL[i];
    }

    let label = format!("Export {}", format.label());
    if ui
        .button(
            id("ed.export.go"),
            footer.cut_top(theme::H_LG),
            ButtonKind::Primary,
            Some(Icon::Save),
            &label,
            true,
        )
        .clicked
    {
        env.actions.push(Action::Export);
    }
}

fn progress_panel(ui: &mut Ui, s: &mut State, env: &mut Env, mut r: Rect) {
    let ExportState::Running {
        format,
        started,
        phase,
        done,
        total,
        bytes,
        ..
    } = &s.export
    else {
        return;
    };
    let (format, started, phase, done, total, bytes) =
        (*format, *started, *phase, *done, *total, *bytes);
    let cancel = r.cut_bottom(theme::H_LG);

    let fraction = match phase {
        Phase::Starting => 0.0,
        Phase::Encoding => done as f32 / total.max(1) as f32,
        Phase::Finishing => 1.0,
    };
    // Eased, so the ring sweeps rather than ticks.
    let shown = ui.animate(id("ed.progress"), fraction, 0.25);

    r.cut_top(theme::S6);
    let dial = r.cut_top(104.0);
    draw_ring(
        ui.canvas,
        pt(dial.cx().round(), dial.cy().round()),
        48.0,
        6.0,
        shown,
        theme::ACCENT,
    );
    let percent = format!("{}%", (shown * 100.0).floor() as u32);
    ui.label(
        dial,
        &percent,
        theme::DISPLAY_NUM,
        theme::TEXT,
        Align::Center,
    );
    r.cut_top(theme::S5);

    let title = format!("Exporting {}", format.label());
    ui.label(
        r.cut_top(theme::S5),
        &title,
        theme::TITLE,
        theme::TEXT,
        Align::Center,
    );
    r.cut_top(theme::S1);
    let detail = match phase {
        Phase::Starting => "Getting ready".to_owned(),
        Phase::Encoding => format!("Frame {} of {total}", (done + 1).min(total)),
        Phase::Finishing => "Finishing the file".to_owned(),
    };
    ui.label(
        r.cut_top(theme::S5),
        &detail,
        theme::LABEL_NUM,
        theme::TEXT_TERTIARY,
        Align::Center,
    );
    r.cut_top(theme::S6);

    let elapsed = (ui.input.time - started).max(0.0);
    stat(ui, &mut r, "Elapsed", &format_span(elapsed));
    // An estimate from the first few frames would swing wildly; wait until
    // there is something to go on.
    let steady = phase == Phase::Encoding && elapsed > 1.0 && done * 25 >= total.max(1);
    let remaining = if phase == Phase::Finishing {
        "a moment".to_owned()
    } else if steady {
        let left = (total - done.min(total)) as f64 * elapsed / done.max(1) as f64;
        format!("about {}", format_span(left.max(1.0)))
    } else {
        "estimating".to_owned()
    };
    stat(ui, &mut r, "Remaining", &remaining);
    // A container's first few bytes of header are not worth reporting.
    if bytes >= 1000 {
        stat(ui, &mut r, "Written so far", &format_bytes(bytes));
    }

    if ui
        .button(
            id("ed.cancel"),
            cancel,
            ButtonKind::Secondary,
            None,
            "Cancel",
            true,
        )
        .clicked
    {
        env.actions.push(Action::CancelExport);
    }
}

/// The round badge that heads the result panels.
fn badge(ui: &mut Ui, r: &mut Rect, icon: Icon, color: Color, grow: f32) {
    let area = r.cut_top(72.0);
    let radius = 32.0 * (0.72 + 0.28 * grow);
    let centre = pt(area.cx().round(), area.cy().round());
    ui.canvas
        .fill_circle(centre, radius, color.with_alpha(0.14));
    crate::gfx::draw_icon(ui.canvas, icon, area, theme::ICON * 1.75, color.fade(grow));
}

fn done_panel(ui: &mut Ui, s: &mut State, env: &mut Env, mut r: Rect) {
    let ExportState::Done {
        path,
        bytes,
        seconds,
        size,
        length,
        shown,
    } = &mut s.export
    else {
        return;
    };
    if !*shown {
        *shown = true;
        ui.set_anim(id("ed.done.pop"), 0.0);
    }
    let pop = ui.animate(id("ed.done.pop"), 1.0, theme::T_SLOW);
    let (path, bytes, seconds, size, length) = (path.clone(), *bytes, *seconds, *size, *length);

    let reveal = r.cut_bottom(theme::H_LG);
    r.cut_bottom(theme::S2);
    let mut second_row = r.cut_bottom(theme::H_MD);
    r.cut_bottom(theme::S4);

    let back = panel_head(ui, &mut r, id("ed.done.back"), "Export", "Back to editing");
    badge(ui, &mut r, Icon::Check, theme::ACCENT, pop);
    r.cut_top(theme::S3);
    ui.label(
        r.cut_top(theme::S5),
        "Saved",
        theme::TITLE,
        theme::TEXT,
        Align::Center,
    );
    r.cut_top(theme::S1);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    ui.label_elided(
        r.cut_top(theme::S5),
        &name,
        theme::LABEL,
        theme::TEXT_SECONDARY,
        Align::Center,
        Elide::Start,
    );
    r.cut_top(theme::S4);

    stat(ui, &mut r, "File size", &format_bytes(bytes));
    stat(ui, &mut r, "Picture", &format!("{} × {}", size.0, size.1));
    stat(ui, &mut r, "Length", &format_time(length));
    stat(ui, &mut r, "Took", &format!("{seconds:.1} s"));
    if let Some(folder) = path.parent() {
        stat(ui, &mut r, "Folder", &display_path(folder));
    }

    let half = ((second_row.w - theme::S2) / 2.0).floor();
    let open = second_row.cut_left(half);
    second_row.cut_left(theme::S2);
    if ui
        .button(
            id("ed.open"),
            open,
            ButtonKind::Secondary,
            Some(Icon::External),
            "Open",
            true,
        )
        .clicked
    {
        env.actions.push(Action::OpenExport);
    }
    if ui
        .button(
            id("ed.again"),
            second_row,
            ButtonKind::Secondary,
            Some(Icon::Record),
            "New recording",
            true,
        )
        .clicked
    {
        env.actions.push(Action::CloseEditor);
    }
    if ui
        .button(
            id("ed.reveal"),
            reveal,
            ButtonKind::Primary,
            Some(Icon::Folder),
            "Show in Files",
            true,
        )
        .clicked
    {
        env.actions.push(Action::RevealExport);
    }
    if back {
        s.export = ExportState::Idle;
        s.panel = Panel::Edit;
    }
}

fn failed_panel(ui: &mut Ui, s: &mut State, env: &mut Env, mut r: Rect) {
    let ExportState::Failed(message) = &s.export else {
        return;
    };
    let message = message.clone();
    let retry = r.cut_bottom(theme::H_LG);
    r.cut_bottom(theme::S4);

    let back = panel_head(
        ui,
        &mut r,
        id("ed.failed.back"),
        "Export",
        "Back to editing",
    );
    badge(ui, &mut r, Icon::Alert, theme::WARNING, 1.0);
    r.cut_top(theme::S3);
    ui.label(
        r.cut_top(theme::S5),
        "Could not export",
        theme::TITLE,
        theme::TEXT,
        Align::Center,
    );
    r.cut_top(theme::S2);
    // The encoder's own words: the only thing that can say what to fix.
    ui.paragraph(
        r,
        &message,
        theme::LABEL,
        theme::TEXT_SECONDARY,
        Align::Center,
        18.0,
        7,
    );

    if ui
        .button(
            id("ed.retry"),
            retry,
            ButtonKind::Primary,
            None,
            "Try again",
            true,
        )
        .clicked
    {
        s.export = ExportState::Idle;
        env.actions.push(Action::Export);
    }
    if back {
        s.export = ExportState::Idle;
        s.panel = Panel::Edit;
    }
}

// --- Keyboard --------------------------------------------------------------------

fn keyboard(ui: &mut Ui, s: &mut State, env: &mut Env) {
    let busy = matches!(s.export, ExportState::Running { .. });
    let duration = s.clip.duration;
    let min_trim = MIN_TRIM.min(duration);

    if ui.key(Key::Space) {
        s.playing = !s.playing;
    }
    if ui.key(Key::Escape) {
        // Back out of the innermost thing first.
        if s.confirm_close {
            s.confirm_close = false;
        } else if busy {
            // An export in flight is only stopped by its own button.
        } else if !matches!(s.export, ExportState::Idle) {
            s.export = ExportState::Idle;
            s.panel = Panel::Edit;
        } else if s.panel == Panel::ExportOptions {
            s.panel = Panel::Edit;
        } else if s.selected.is_some() {
            s.selected = None;
            s.drag = None;
        } else {
            request_close(s, env);
        }
    }
    for k in ui.keys().to_vec() {
        if k.mods.alt || k.mods.logo {
            continue;
        }
        if k.mods.ctrl {
            match k.key {
                Key::Char('z') if k.mods.shift => s.redo(),
                Key::Char('z') => s.undo(),
                Key::Char('y') => s.redo(),
                Key::Char('e') | Key::Char('s') if !busy && !k.repeat => {
                    env.actions.push(Action::Export)
                }
                _ => {}
            }
            continue;
        }
        let trim = &mut s.edit.trim;
        let last = (trim.1 - 1e-4).max(trim.0);
        let i = s.clip.index_at(s.pos);
        match k.key {
            Key::Left | Key::Right => {
                s.playing = false;
                let forward = k.key == Key::Right;
                let to = if k.mods.shift {
                    s.pos + if forward { 1.0 } else { -1.0 }
                } else if forward {
                    s.clip.frames[(i + 1).min(s.clip.frames.len() - 1)].pts
                } else {
                    s.clip.frames[i.saturating_sub(1)].pts
                };
                s.pos = to.clamp(trim.0, last);
            }
            Key::Home => s.pos = trim.0,
            Key::End => s.pos = last,
            Key::Char('i') | Key::Char('[') => trim.0 = s.pos.min(trim.1 - min_trim).max(0.0),
            Key::Char('o') | Key::Char(']') => trim.1 = s.pos.max(trim.0 + min_trim).min(duration),
            Key::Delete | Key::Backspace if s.tab == Tab::Blur && !busy => s.remove_selected(),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(w: u32, h: u32) -> Clip {
        let mut writer = crate::capture::store::ClipWriter::create(w, h).unwrap();
        writer.push(&vec![0u8; (w * h * 4) as usize], 0.0).unwrap();
        writer.finish(1.0).unwrap()
    }

    /// The largest picture the stage can show, logical pixels.
    fn room(l: &Layout) -> (f32, f32) {
        (
            l.stage.0 - 2.0 * STAGE_MARGIN,
            l.stage.1 - 2.0 * STAGE_MARGIN,
        )
    }

    #[test]
    fn small_clips_fit_at_one_to_one_with_a_frame_around_them() {
        let l = layout(&clip(720, 460), 1.0, Some((1920, 1080)));
        // The recording plus the default frame (7.2% of the short side on
        // each side) must not need scaling down.
        let framed = (720.0 + 2.0 * 0.072 * 460.0, 460.0 + 2.0 * 0.072 * 460.0);
        assert!(room(&l).0 >= framed.0 && room(&l).1 >= framed.1, "{l:?}");
        // On a 2x output the same pixels take half the logical space.
        let l2 = layout(&clip(1440, 920), 2.0, Some((1920, 1080)));
        assert_eq!(l2.stage, l.stage);
    }

    #[test]
    fn the_window_fits_the_screen_and_the_inspector_fits_the_window() {
        for screen in [(1366, 768), (1920, 1080), (2560, 1440), (3840, 2160)] {
            for size in [
                (300, 200),
                (720, 460),
                (1920, 1080),
                (3840, 2160),
                (400, 1600),
            ] {
                let l = layout(&clip(size.0, size.1), 1.0, Some(screen));
                assert!(
                    l.width <= screen.0 as f32 && l.height <= screen.1 as f32,
                    "{size:?} on {screen:?}: {l:?}"
                );
                assert!(
                    l.stage.1 + UNDER_STAGE >= inspector_height(),
                    "{size:?} on {screen:?}: {l:?}"
                );
                assert!(l.stage.0 >= 320.0);
            }
        }
        // A bigger display gets a bigger stage for a big recording.
        let hd = layout(&clip(3840, 2160), 1.0, Some((1920, 1080)));
        let uhd = layout(&clip(3840, 2160), 1.0, Some((3840, 2160)));
        assert!(uhd.stage.0 > hd.stage.0 && uhd.stage.1 > hd.stage.1);
        // 1080p on a 1080p display previews at exactly half size.
        assert_eq!(
            room(&layout(&clip(1920, 1080), 1.0, Some((1920, 1080)))),
            (960.0, 540.0)
        );
    }

    #[test]
    fn stage_and_source_coordinates_round_trip() {
        let edit = Edit::new(
            1.0,
            FrameStyle {
                background: 1,
                ..FrameStyle::default()
            },
        );
        let lay = compose::layout(
            (1920, 1080),
            &edit,
            Target::Fit {
                max_w: 960,
                max_h: 540,
            },
            false,
        );
        let scale = 1.0f32;
        let view = StageView {
            inner: rect(
                20.0 + lay.inner.0 as f32 / scale,
                30.0 + lay.inner.1 as f32 / scale,
                lay.inner.2 as f32 / scale,
                lay.inner.3 as f32 / scale,
            ),
            lay,
            k: scale as f64 / lay.scale,
        };
        let px = PxRect::new(400, 300, 640, 200);
        let back = view.to_source(view.to_stage(px));
        for (a, b) in [
            (px.x, back.x),
            (px.y, back.y),
            (px.w, back.w),
            (px.h, back.h),
        ] {
            assert!(a.abs_diff(b) <= 3, "{px:?} -> {back:?}");
        }
        // Nothing maps outside the recording.
        let all = view.to_source(rect(-500.0, -500.0, 5000.0, 5000.0));
        assert_eq!(all, PxRect::new(0, 0, 1920, 1080));
        // A move keeps the size to the pixel, and stays inside.
        let moved = view.moved(px, rect(100_000.0, 100_000.0, 1.0, 1.0));
        assert_eq!((moved.w, moved.h), (640, 200));
        assert_eq!((moved.right(), moved.bottom()), (1920, 1080));
    }

    #[test]
    fn undo_and_redo_walk_the_committed_edits() {
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| {});
        let mut ed = Editor::new(
            SurfaceId::default(),
            Arc::new(clip(64, 64)),
            wake,
            FrameStyle::default(),
        );
        let s = &mut ed.s;
        let original = s.edit.clone();
        s.edit.zones.push(Zone {
            rect: PxRect::new(1, 2, 30, 30),
            style: ZoneStyle::Blur,
        });
        s.commit();
        s.edit.frame.padding = 0.9;
        s.commit();
        // Committing with nothing changed adds no step.
        s.commit();
        assert_eq!(s.history.undo.len(), 2);
        s.undo();
        assert_eq!(s.edit.frame.padding, original.frame.padding);
        assert_eq!(s.edit.zones.len(), 1);
        s.undo();
        assert_eq!(s.edit, original);
        s.undo();
        assert_eq!(s.edit, original);
        s.redo();
        s.redo();
        assert_eq!(s.edit.frame.padding, 0.9);
        // A fresh change drops the redo branch.
        s.undo();
        s.edit.crop = Some(PxRect::new(0, 0, 10, 10));
        s.commit();
        assert!(s.history.redo.is_empty());
    }

    #[test]
    fn time_formats() {
        assert_eq!(format_time(0.0), "0:00.0");
        assert_eq!(format_time(4.26), "0:04.2");
        assert_eq!(format_time(72.0), "1:12.0");
        assert_eq!(format_time(-1.0), "0:00.0");
        assert_eq!(format_span(67.4), "1:07");
        assert_eq!(format_span(0.2), "0:00");
    }
}
