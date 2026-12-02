//! The application: one state machine, three kinds of surface.
//!
//! ```text
//!   Idle ─▶ Selecting ─▶ Preparing ─▶ Arming ─▶ Recording ─▶ Finishing ─▶ Review
//!    ▲          │                                                         │
//!    └──────────┴─────────────────────────────────────────────────────────┘
//! ```
//!
//! - **Idle**: the toolbar window.
//! - **Selecting**: a see-through overlay over the live desktop for picking
//!   a region (no screenshot is ever taken).
//! - **Arming**: the capture session is already open and warming up while
//!   the toolbar gets out of the shot and an optional countdown runs.
//! - **Recording / Finishing**: outline and controls live in the overlay.
//! - **Review**: the editor window, with the recording on a looping preview.
//!
//! Screens never call the platform during a pass; they push [`Action`]s,
//! which are applied between passes in [`App::apply_actions`].

mod chrome;
mod editor;
mod player;
mod selector;
mod toolbar;

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use crate::capture::{self, Clip, Recorder, Target};
use crate::config::{CaptureMode, Config};
use crate::gfx::{Canvas, Fonts, Rect};
use crate::platform::{Driver, Event, Frame, OutputGeometry, SurfaceId, WindowOptions, Wl};
use crate::theme;

/// Time for the toolbar's closing animation to clear the screen before the
/// first frame is recorded.
const SETTLE_SECONDS: f64 = 0.30;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    Idle,
    Selecting,
    /// The user asked to record; waiting to learn where the overlay sits
    /// before a session for that exact area can be opened.
    Preparing,
    /// Session open and warming up. Recording begins at `go_at` (seconds
    /// on the platform clock).
    Arming {
        go_at: f64,
    },
    Recording,
    Finishing,
    Review,
}

/// Requests from a screen, applied between passes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Action {
    Quit,
    OpenSelector,
    CloseSelector {
        keep: bool,
    },
    StartRecording,
    StopRecording,
    TogglePause,
    CloseEditor,
    ChooseOutputDir,
    Export,
    CancelExport,
    RevealExport,
    /// Open the exported file with its default application.
    OpenExport,
}

pub struct App {
    cfg: Config,
    cfg_saved: Config,
    fonts: Fonts,
    stage: Stage,
    quit: bool,
    wake: Arc<dyn Fn() + Send + Sync>,

    toolbar: Option<toolbar::Toolbar>,
    overlay: Option<chrome::Overlay>,
    editor: Option<editor::Editor>,

    recorder: Option<Recorder>,
    capture_tx: Sender<capture::Event>,
    capture_rx: Receiver<capture::Event>,
    /// Size of the live stream in pixels, once known.
    stream_size: Option<(u32, u32)>,
    /// Results from helper threads (folder chooser, exports, calibration).
    task_tx: Sender<TaskResult>,
    task_rx: Receiver<TaskResult>,

    actions: Vec<Action>,
    /// Where the overlay's top-left sits relative to its output's corner
    /// (logical pixels), and the overlay size that was measured at.
    overlay_origin: Option<(i32, i32)>,
    overlay_measured_for: Option<(f32, f32)>,
    /// How the compositor's own coordinates relate to logical pixels.
    stage_layout: capture::session::StageLayout,
    /// The output the toolbar was last seen on.
    output: Option<OutputGeometry>,
    /// Shown in the toolbar until dismissed.
    error: Option<String>,
    /// Video encoders found on this machine (none until the probe that
    /// starts with the app reports back).
    tools: Arc<crate::export::Tools>,
}

pub(crate) enum TaskResult {
    OutputDir(Option<std::path::PathBuf>),
    /// Offset of the overlay within its output, and the stage layout.
    OverlayOrigin(Option<(i32, i32)>, capture::session::StageLayout),
    Export(crate::export::Progress),
    Tools(crate::export::Tools),
}

impl App {
    pub fn new(wl: &mut Wl) -> App {
        capture::store::remove_stale_scratch();
        let cfg = Config::load();
        let (capture_tx, capture_rx) = mpsc::channel();
        let (task_tx, task_rx) = mpsc::channel();
        let ping = wl.waker();
        let mut app = App {
            cfg_saved: cfg.clone(),
            cfg,
            fonts: Fonts::new(),
            stage: Stage::Idle,
            quit: false,
            wake: Arc::new(move || ping.ping()),
            toolbar: None,
            overlay: None,
            editor: None,
            recorder: None,
            capture_tx,
            capture_rx,
            stream_size: None,
            task_tx,
            task_rx,
            actions: Vec::new(),
            overlay_origin: None,
            overlay_measured_for: None,
            stage_layout: capture::session::StageLayout::LOGICAL,
            output: None,
            error: None,
            tools: Arc::new(crate::export::Tools::default()),
        };
        app.show_toolbar(wl);
        // Asking ffmpeg what it can encode takes a moment; do it now, in
        // the background, so the answer is there long before an export.
        let (tx, wake) = (app.task_tx.clone(), app.wake.clone());
        std::thread::spawn(move || {
            let _ = tx.send(TaskResult::Tools(crate::export::tools::detect()));
            wake();
        });
        app
    }

    pub fn should_quit(&self) -> bool {
        self.quit
    }

    /// Longest the event loop may sleep.
    pub fn timeout(&self, wl: &Wl) -> Option<Duration> {
        let mut t = wl.timeout();
        if let Stage::Arming { go_at } = self.stage {
            let left = Duration::from_secs_f64((go_at - wl.now()).max(0.0));
            t = Some(t.map_or(left, |x| x.min(left)));
        }
        t
    }

    fn show_toolbar(&mut self, wl: &mut Wl) {
        if self.toolbar.is_none() {
            let id = wl.create_window(WindowOptions {
                title: "Heartkelp",
                size: (toolbar::WIDTH as u32, toolbar::HEIGHT as u32),
                margin: theme::SHADOW_MARGIN as u32,
            });
            self.toolbar = Some(toolbar::Toolbar::new(id));
        }
    }

    fn hide_toolbar(&mut self, wl: &mut Wl) {
        if let Some(t) = self.toolbar.take() {
            if let Some(o) = wl.output_of(t.id) {
                self.output = Some(o);
            }
            wl.destroy(t.id);
        }
    }

    /// Process everything that arrived since the last iteration.
    pub fn handle_events(&mut self, wl: &mut Wl) {
        if let Some(o) = self.toolbar.as_ref().and_then(|t| wl.output_of(t.id))
            && self.output.as_ref() != Some(&o)
        {
            self.output = Some(o);
        }
        while let Some((id, event)) = wl.events.pop_front() {
            match event {
                Event::CloseRequested => {
                    if self.editor.as_ref().is_some_and(|e| e.id == id) {
                        self.actions.push(Action::CloseEditor);
                    } else if self.overlay.as_ref().is_some_and(|o| o.id == id) {
                        // The compositor closed the overlay (Alt+F4): treat
                        // it as the natural "I'm done" for the current stage.
                        match self.stage {
                            Stage::Selecting => {
                                self.actions.push(Action::CloseSelector { keep: false })
                            }
                            Stage::Preparing | Stage::Arming { .. } | Stage::Recording => {
                                self.actions.push(Action::StopRecording)
                            }
                            _ => {}
                        }
                    } else {
                        self.actions.push(Action::Quit);
                    }
                }
                Event::OverlayReady { size } => {
                    if let Some(o) = self.overlay.as_mut().filter(|o| o.id == id) {
                        o.size = Some(size);
                        wl.request_frame(id);
                    }
                    self.calibrate_overlay(wl);
                    self.launch_capture(wl);
                }
            }
        }

        // Preview and thumbnail workers wake the loop when they finish.
        if let Some(e) = &mut self.editor {
            // While playing, the next animation frame shows the new
            // picture anyway; only a still editor needs waking for it.
            if e.poll() && !e.is_playing() {
                wl.request_frame(e.id);
            }
        }
        while let Ok(event) = self.capture_rx.try_recv() {
            self.on_capture(wl, event);
        }
        while let Ok(result) = self.task_rx.try_recv() {
            self.on_task(wl, result);
        }

        if let Stage::Arming { go_at } = self.stage {
            let overlay_up = self.overlay.as_ref().is_some_and(|o| o.size.is_some());
            if wl.now() >= go_at && self.stream_size.is_some() && overlay_up {
                if let Some(r) = &self.recorder {
                    r.begin();
                }
                self.stage = Stage::Recording;
                self.refresh_overlay(wl);
            }
        }
        self.apply_actions(wl);
    }

    /// Apply what the screens asked for during the last passes.
    pub fn apply_actions(&mut self, wl: &mut Wl) {
        for action in std::mem::take(&mut self.actions) {
            crate::trace!("action {action:?} in stage {:?}", self.stage);
            match action {
                Action::Quit => self.quit = true,
                Action::OpenSelector => self.open_selector(wl),
                Action::CloseSelector { keep } => self.close_selector(wl, keep),
                Action::StartRecording => self.start_recording(wl),
                Action::StopRecording => self.stop_recording(wl),
                Action::TogglePause => {
                    if let Some(r) = &self.recorder {
                        if r.clock.is_paused() {
                            r.resume()
                        } else {
                            r.pause()
                        }
                    }
                    self.refresh_overlay(wl);
                }
                Action::CloseEditor => self.close_editor(wl),
                Action::ChooseOutputDir => self.choose_output_dir(),
                Action::Export => self.start_export(wl),
                Action::CancelExport => {
                    if let Some(e) = &mut self.editor {
                        e.cancel_export();
                    }
                }
                Action::RevealExport => {
                    if let Some(path) = self.editor.as_ref().and_then(|e| e.saved_path()) {
                        crate::desktop::reveal(path);
                    }
                }
                Action::OpenExport => {
                    if let Some(path) = self.editor.as_ref().and_then(|e| e.saved_path()) {
                        crate::desktop::open(path);
                    }
                }
            }
        }
        if self.cfg != self.cfg_saved {
            // Settings are tiny; saving on every change keeps them durable
            // without a "save" step anywhere in the UI.
            if let Err(e) = self.cfg.save() {
                eprintln!("heartkelp: could not save settings: {e}");
            }
            self.cfg_saved = self.cfg.clone();
        }
    }

    fn refresh_overlay(&self, wl: &mut Wl) {
        if let Some(o) = &self.overlay {
            wl.request_frame(o.id);
        }
    }

    // --- Selecting -----------------------------------------------------------

    fn open_selector(&mut self, wl: &mut Wl) {
        if self.stage != Stage::Idle {
            return;
        }
        if let Some(t) = &self.toolbar
            && let Some(o) = wl.output_of(t.id)
        {
            self.output = Some(o);
        }
        let Some(id) = wl.create_overlay("Heartkelp") else {
            self.error = Some("This compositor cannot show a selection overlay".into());
            return;
        };
        self.error = None;
        let initial = self.cfg.region.map(|[x, y, w, h]| Rect {
            x: x as f32,
            y: y as f32,
            w: w as f32,
            h: h as f32,
        });
        self.overlay = Some(chrome::Overlay::selecting(id, initial));
        self.stage = Stage::Selecting;
    }

    fn close_selector(&mut self, wl: &mut Wl, keep: bool) {
        if self.stage != Stage::Selecting {
            return;
        }
        if let Some(o) = self.overlay.take() {
            if keep && let Some(r) = o.selection() {
                self.cfg.region = Some([r.x as i32, r.y as i32, r.w as i32, r.h as i32]);
                self.cfg.mode = CaptureMode::Region;
            }
            wl.destroy(o.id);
        }
        self.stage = Stage::Idle;
        if let Some(t) = &self.toolbar {
            wl.request_frame(t.id);
        }
    }

    // --- Recording -----------------------------------------------------------

    fn start_recording(&mut self, wl: &mut Wl) {
        if !matches!(self.stage, Stage::Idle | Stage::Selecting) || self.recorder.is_some() {
            return;
        }
        // Coming from the selector, adopt its selection.
        if self.stage == Stage::Selecting
            && let Some(r) = self.overlay.as_ref().and_then(|o| o.selection())
        {
            self.cfg.region = Some([r.x as i32, r.y as i32, r.w as i32, r.h as i32]);
            self.cfg.mode = CaptureMode::Region;
        }
        if let Some(t) = &self.toolbar
            && let Some(o) = wl.output_of(t.id)
        {
            self.output = Some(o);
        }
        if self.output.is_none() {
            self.output = wl.outputs().into_iter().next();
        }
        if self.output.is_none() {
            self.error = Some("No display found to record".into());
            return;
        }
        let region = match self.cfg.mode {
            CaptureMode::Region => match self.cfg.region {
                Some([x, y, w, h]) => Some(Rect {
                    x: x as f32,
                    y: y as f32,
                    w: w as f32,
                    h: h as f32,
                }),
                None => return self.open_selector(wl),
            },
            CaptureMode::Screen => None,
        };

        // The overlay carries the outline and controls. Reuse the selector's
        // if we came from there, otherwise open one.
        match self.overlay.as_mut() {
            Some(o) => o.become_chrome(region),
            None => match wl.create_overlay("Heartkelp") {
                Some(id) => self.overlay = Some(chrome::Overlay::chrome(id, region)),
                None => {
                    self.error = Some("This compositor cannot show recording controls".into());
                    return;
                }
            },
        }
        self.error = None;
        self.hide_toolbar(wl);
        self.stage = Stage::Preparing;
        self.calibrate_overlay(wl);
        self.launch_capture(wl);
        self.refresh_overlay(wl);
    }

    /// Open the capture session as soon as everything it needs is known.
    fn launch_capture(&mut self, wl: &mut Wl) {
        if self.stage != Stage::Preparing {
            return;
        }
        let Some(output) = self.output.clone() else {
            return;
        };
        let target = match (self.cfg.mode, self.cfg.region) {
            (CaptureMode::Region, Some([x, y, w, h])) => {
                // A region is in overlay coordinates; the session wants
                // global ones, so the overlay's origin must be known first.
                let Some((ox, oy)) = self.overlay_origin else {
                    return;
                };
                // A remembered region may predate a resolution or dock
                // change; keep only the part that is still on the overlay.
                let saved = Rect {
                    x: x as f32,
                    y: y as f32,
                    w: w as f32,
                    h: h as f32,
                };
                let bounds = self
                    .overlay
                    .as_ref()
                    .and_then(|o| o.size)
                    .map(|(w, h)| Rect {
                        x: 0.0,
                        y: 0.0,
                        w,
                        h,
                    });
                let Some(fitted) = bounds.map_or(Some(saved), |b| selector::fit_into(saved, b))
                else {
                    self.cfg.region = None;
                    return self.abort_recording(
                        wl,
                        Some("The saved region is off screen. Select a new one.".into()),
                    );
                };
                if fitted != saved {
                    self.cfg.region = Some([
                        fitted.x as i32,
                        fitted.y as i32,
                        fitted.w as i32,
                        fitted.h as i32,
                    ]);
                    if let Some(o) = &mut self.overlay {
                        o.set_region(Some(fitted));
                    }
                }
                // Local to the output, in logical pixels...
                let (lx, ly) = (fitted.x as i32 + ox, fitted.y as i32 + oy);
                // ...and the same rectangle in the compositor's own units.
                let k = self.stage_layout.scale;
                let (sx, sy) = self.stage_layout.origin.unwrap_or(output.position);
                let stage = [
                    sx + (lx as f64 * k).round() as i32,
                    sy + (ly as f64 * k).round() as i32,
                    (fitted.w as f64 * k).round() as i32,
                    (fitted.h as f64 * k).round() as i32,
                ];
                Target::Region {
                    x: output.position.0 + lx,
                    y: output.position.1 + ly,
                    width: fitted.w as u32,
                    height: fitted.h as u32,
                    stage,
                    output_position: output.position,
                    output_size: output.size,
                }
            }
            _ => Target::Screen {
                connector: output.name.clone(),
                position: output.position,
                size: output.size,
            },
        };
        self.stream_size = None;
        let wake = self.wake.clone();
        self.recorder = Some(Recorder::start(
            capture::Request {
                target,
                fps: self.cfg.fps,
                show_cursor: self.cfg.show_cursor,
                restore_token: self.cfg.portal_restore_token.clone(),
            },
            self.capture_tx.clone(),
            move || wake(),
        ));
        let lead = (self.cfg.countdown as f64).max(SETTLE_SECONDS);
        self.stage = Stage::Arming {
            go_at: wl.now() + lead,
        };
        self.refresh_overlay(wl);
    }

    fn stop_recording(&mut self, wl: &mut Wl) {
        match self.stage {
            Stage::Recording => {
                if let Some(r) = &mut self.recorder {
                    r.stop();
                }
                self.stage = Stage::Finishing;
                self.refresh_overlay(wl);
            }
            // Stopped before anything was recorded: just back out.
            Stage::Preparing | Stage::Arming { .. } => self.abort_recording(wl, None),
            _ => {}
        }
    }

    /// Tear down a recording that produced nothing and return to idle.
    fn abort_recording(&mut self, wl: &mut Wl, error: Option<String>) {
        if let Some(mut r) = self.recorder.take() {
            r.cancel();
        }
        if let Some(o) = self.overlay.take() {
            wl.destroy(o.id);
        }
        self.stage = Stage::Idle;
        self.error = error;
        self.show_toolbar(wl);
    }

    fn on_capture(&mut self, wl: &mut Wl, event: capture::Event) {
        crate::trace!("capture event {event:?} in stage {:?}", self.stage);
        match event {
            capture::Event::Ready { width, height, .. } => {
                self.stream_size = Some((width, height));
                self.refresh_overlay(wl);
            }
            capture::Event::RestoreToken(token) => self.cfg.portal_restore_token = Some(token),
            capture::Event::Ended => match self.stage {
                // Stopped from the desktop's own screen-sharing indicator.
                Stage::Recording => self.stop_recording(wl),
                // Ended before it began. Going back to the toolbar without
                // a word would look like the click on Record was ignored.
                Stage::Arming { .. } => self.abort_recording(
                    wl,
                    Some("Screen sharing ended before recording started. Try again.".into()),
                ),
                _ => {}
            },
            capture::Event::Finished(clip) => {
                self.recorder = None;
                if let Some(o) = self.overlay.take() {
                    wl.destroy(o.id);
                }
                self.open_editor(wl, clip);
            }
            capture::Event::Failed(message) => {
                if self.recorder.is_some() {
                    self.abort_recording(wl, Some(message));
                }
            }
        }
    }

    // --- Review --------------------------------------------------------------

    fn open_editor(&mut self, wl: &mut Wl, clip: Arc<Clip>) {
        let size = editor::window_size(&clip, self.output.as_ref().map(|o| o.size));
        let id = wl.create_window(WindowOptions {
            title: "Heartkelp",
            size: (size.0 as u32, size.1 as u32),
            margin: theme::SHADOW_MARGIN as u32,
        });
        self.editor = Some(editor::Editor::new(
            id,
            clip,
            self.wake.clone(),
            self.cfg.frame,
        ));
        self.stage = Stage::Review;
    }

    fn close_editor(&mut self, wl: &mut Wl) {
        if let Some(mut e) = self.editor.take() {
            wl.destroy(e.id);
            e.abort_export();
        }
        self.stage = Stage::Idle;
        self.show_toolbar(wl);
    }

    fn start_export(&mut self, wl: &mut Wl) {
        let Some(editor) = &mut self.editor else {
            return;
        };
        if editor.is_exporting() {
            return;
        }
        // A format whose encoder is missing falls back to the built-in one.
        let format = if self.tools.available(self.cfg.format) {
            self.cfg.format
        } else {
            crate::export::Format::Gif
        };
        let (tx, wake) = (self.task_tx.clone(), self.wake.clone());
        let job = crate::export::start(
            crate::export::Settings {
                clip: editor.clip().clone(),
                edit: editor.edit().clone(),
                format,
                scale_percent: self.cfg.export_scale,
                fps: self.cfg.export_fps,
                quality: self.cfg.quality,
                dir: self.cfg.output_dir.clone(),
                tools: self.tools.clone(),
            },
            move |progress| {
                let _ = tx.send(TaskResult::Export(progress));
                wake();
            },
        );
        editor.begin_export(job, format, wl.now());
        wl.request_frame(editor.id);
    }

    // --- Helper threads ------------------------------------------------------

    fn choose_output_dir(&mut self) {
        let tx = self.task_tx.clone();
        let wake = self.wake.clone();
        let current = self.cfg.output_dir.clone();
        std::thread::spawn(move || {
            let _ = tx.send(TaskResult::OutputDir(crate::desktop::choose_folder(
                &current,
            )));
            wake();
        });
    }

    /// Find out where the overlay sits on the desktop. Maximized windows
    /// start at the work area, whose origin Wayland does not tell clients.
    fn calibrate_overlay(&mut self, wl: &mut Wl) {
        // Only regions need it; a screen recording has no use for the
        // origin, and should not have a marker flash in its first frames.
        let needed = self.stage == Stage::Selecting
            || (self.stage == Stage::Preparing && self.cfg.mode == CaptureMode::Region);
        let Some(o) = self.overlay.as_mut() else {
            return;
        };
        let Some(size) = o.size else { return };
        // A different overlay size means the work area changed (dock
        // moved, resolution changed): the old measurement is void.
        if self.overlay_measured_for != Some(size) {
            self.overlay_origin = None;
        }
        if !needed || self.overlay_origin.is_some() || o.calibrating {
            return;
        }
        let Some(output) = wl.output_of(o.id).or_else(|| self.output.clone()) else {
            return;
        };
        // The overlay may have opened on a different display than the
        // toolbar; from here on that display is the one being recorded.
        self.output = Some(output.clone());
        o.calibrating = true;
        self.overlay_measured_for = Some(size);
        wl.request_frame(o.id);
        let tx = self.task_tx.clone();
        let wake = self.wake.clone();
        std::thread::spawn(move || {
            // Give the compositor a moment to present the marker.
            std::thread::sleep(Duration::from_millis(120));
            let origin = chrome::locate_marker(&output);
            let layout = capture::session::mutter_stage(&output.name);
            let _ = tx.send(TaskResult::OverlayOrigin(origin, layout));
            wake();
        });
    }

    fn on_task(&mut self, wl: &mut Wl, result: TaskResult) {
        match result {
            TaskResult::OutputDir(Some(dir)) => {
                self.cfg.output_dir = dir;
                if let Some(t) = &self.toolbar {
                    wl.request_frame(t.id);
                }
            }
            TaskResult::OutputDir(None) => {}
            TaskResult::OverlayOrigin(origin, layout) => {
                // Without a measurement, assume the overlay starts at the
                // output's own corner (true whenever panels sit on the
                // bottom or right, and for layer-shell style overlays).
                self.overlay_origin = Some(origin.unwrap_or((0, 0)));
                self.stage_layout = layout;
                crate::trace!(
                    "overlay origin {:?} (measured: {}), {layout:?}",
                    self.overlay_origin,
                    origin.is_some()
                );
                if let Some(o) = &mut self.overlay {
                    o.calibrating = false;
                    wl.request_frame(o.id);
                }
                self.launch_capture(wl);
            }
            TaskResult::Export(progress) => {
                if let Some(e) = &mut self.editor {
                    e.on_export(progress);
                    wl.request_frame(e.id);
                }
            }
            TaskResult::Tools(tools) => {
                crate::trace!("encoders: {tools:?}");
                self.tools = Arc::new(tools);
                if let Some(e) = &self.editor {
                    wl.request_frame(e.id);
                }
            }
        }
    }

    /// Release everything that outlives the event loop.
    pub fn shutdown(&mut self) {
        if let Some(mut r) = self.recorder.take() {
            r.cancel();
        }
        if let Some(mut e) = self.editor.take() {
            e.abort_export();
        }
    }
}

impl Driver for App {
    fn frame(&mut self, id: SurfaceId, frame: &mut Frame) {
        if self.toolbar.as_ref().is_some_and(|t| t.id == id) {
            toolbar::frame(self, frame);
        } else if self.overlay.as_ref().is_some_and(|o| o.id == id) {
            chrome::frame(self, frame);
        } else if self.editor.as_ref().is_some_and(|e| e.id == id) {
            editor::frame(self, frame);
        }
    }

    fn paint_layer(&mut self, id: SurfaceId, layer: u32, canvas: &mut Canvas, size: (f32, f32)) {
        if self.overlay.as_ref().is_some_and(|o| o.id == id) {
            chrome::paint_layer(self, layer, canvas, size);
        }
    }
}
