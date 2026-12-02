//! Wayland platform layer.
//!
//! Everything on screen is a `wl_shm` buffer drawn on the CPU. There is no
//! GPU context anywhere in the process, on purpose:
//!
//! - shm buffers composite with real per-pixel alpha on every stack, so
//!   rounded windows, soft shadows and see-through overlays just work;
//! - presenting is `attach + commit`, which never blocks. Repaints are paced
//!   by `wl_surface.frame` callbacks, so an occluded surface simply stops
//!   being asked to draw. Nothing can deadlock inside a buffer swap.
//!
//! Two kinds of surface exist:
//!
//! - **Windows**: one toplevel, redrawn in full each frame (they are small).
//!   A transparent margin around the content carries the drop shadow; the
//!   margin is excluded from the window geometry and the input region.
//! - **Overlays**: a transparent maximized toplevel carrying a stack of
//!   *layers* (subsurfaces). A layer is either a solid colour — a 1x1 buffer
//!   stretched by `wp_viewport`, so moving or resizing it costs no pixels at
//!   all — or a small painted pixmap. Dragging a selection therefore only
//!   sends positions; the compositor does the rest on the GPU, atomically.
//!
//! Input is not delivered as callbacks. Events are folded into each
//! surface's [`Input`], the surface is marked for a *pass*, and
//! [`Wl::pump`] runs one immediate-mode pass per marked surface via the
//! [`Driver`]. A pass always runs promptly, even when nothing can be
//! presented yet (it then draws into a null canvas and repaints on the next
//! frame callback), so input is never held hostage by frame pacing.

pub mod keyboard;

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use smithay_client_toolkit as sctk;

use sctk::activation::{ActivationHandler, ActivationState, RequestData};
use sctk::compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region};
use sctk::dispatch2::Dispatch2;
use sctk::output::{OutputHandler, OutputState};
use sctk::reexports::calloop::EventLoop;
use sctk::reexports::calloop::ping::{Ping, make_ping};
use sctk::reexports::calloop_wayland_source::WaylandSource;
use sctk::registry::{ProvidesRegistryState, RegistryState};
use sctk::seat::pointer::{
    PointerEvent, PointerEventKind, PointerHandler, ThemeSpec, ThemedPointer,
};
use sctk::seat::{Capability, SeatHandler, SeatState};
use sctk::shell::WaylandSurface;
use sctk::shell::xdg::window::{Window, WindowConfigure, WindowDecorations, WindowHandler};
use sctk::shell::xdg::{XdgShell, XdgSurface};
use sctk::shm::raw::RawPool;
use sctk::shm::slot::{Buffer, SlotPool};
use sctk::shm::{Shm, ShmHandler};
use sctk::subcompositor::SubcompositorState;
use wayland_client::backend::ObjectId;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{
    wl_buffer, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_subsurface, wl_surface,
};
use wayland_client::{Connection, Proxy, QueueHandle, WEnum};
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_manager_v1::WpFractionalScaleManagerV1;
use wayland_protocols::wp::fractional_scale::v1::client::wp_fractional_scale_v1::{
    self, WpFractionalScaleV1,
};
use wayland_protocols::wp::viewporter::client::wp_viewport::WpViewport;
use wayland_protocols::wp::viewporter::client::wp_viewporter::WpViewporter;

use crate::gfx::{Canvas, Color, Point, Rect, pt};

pub use keyboard::{Key, KeyPress, Mods};
pub use sctk::seat::pointer::CursorIcon;

pub type SurfaceId = u32;

const APP_ID: &str = "heartkelp";

/// Animation never runs faster than this fraction of the display's frame
/// interval (slightly under one, so real vsync callbacks always pass).
const FRAME_SLACK: f64 = 0.9;

pub const BTN_LEFT: u8 = 1;
pub const BTN_RIGHT: u8 = 2;
pub const BTN_MIDDLE: u8 = 4;

/// Everything a UI pass may know about the user. Positions are logical
/// pixels local to the surface's content; edge-triggered fields (`pressed`,
/// `released`, `scroll`, `keys`) hold what happened since the previous pass
/// and are cleared after each one.
#[derive(Clone, Debug, Default)]
pub struct Input {
    pub pointer: Option<Point>,
    /// Buttons currently held (`BTN_*` bits).
    pub down: u8,
    pub pressed: u8,
    pub released: u8,
    /// Where the left button went down.
    pub press_pos: Option<Point>,
    pub scroll: f32,
    pub keys: Vec<KeyPress>,
    pub mods: Mods,
    pub focused: bool,
    /// Seconds since startup, and since the previous pass.
    pub time: f64,
    pub dt: f32,
}

/// What the app asks of the platform at the end of a pass.
#[derive(Default)]
pub struct FrameOut {
    pub cursor: Option<CursorIcon>,
    /// Run another pass after this many seconds. Zero (or anything shorter
    /// than a frame) means "on the next frame callback": the right choice
    /// for animations, since it stops by itself while the surface is hidden.
    pub repaint_in: Option<f32>,
    /// Begin an interactive move with the press that just happened.
    pub start_move: bool,
    /// Windows: change the content size (applies from the next pass).
    pub resize: Option<(u32, u32)>,
    /// Overlays: the complete layer stack, bottom first.
    pub layers: Vec<LayerSpec>,
    /// Overlays: where the surface accepts pointer input.
    pub input_region: Option<InputRegion>,
}

pub struct Frame<'a> {
    pub canvas: Canvas<'a>,
    /// Content size in logical pixels.
    pub size: (f32, f32),
    pub scale: f32,
    pub input: &'a Input,
    pub out: FrameOut,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LayerContent {
    Solid(Color),
    /// Painted by [`Driver::paint_layer`]; repainted when `version` or the
    /// layer's size changes.
    Paint {
        version: u64,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct LayerSpec {
    /// Stable identity across passes.
    pub id: u32,
    /// Position and size in overlay-local logical pixels.
    pub rect: Rect,
    pub content: LayerContent,
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputRegion {
    /// Nothing: every click falls through to whatever is underneath.
    None,
    Full,
    Rects(Vec<Rect>),
}

/// Asynchronous notifications for the app, drained from [`Wl::events`].
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    CloseRequested,
    /// An overlay learned its size (it is maximized by the compositor).
    OverlayReady {
        size: (f32, f32),
    },
}

/// The app side of a pass.
pub trait Driver {
    /// Run one immediate-mode pass for `id`: read `frame.input`, draw into
    /// `frame.canvas` (windows) or declare `frame.out.layers` (overlays).
    fn frame(&mut self, id: SurfaceId, frame: &mut Frame);

    /// Paint one overlay layer whose content is [`LayerContent::Paint`].
    fn paint_layer(&mut self, id: SurfaceId, layer: u32, canvas: &mut Canvas, size: (f32, f32));
}

pub struct WindowOptions<'a> {
    pub title: &'a str,
    /// Content size in logical pixels.
    pub size: (u32, u32),
    /// Transparent margin around the content for the shadow.
    pub margin: u32,
}

struct Layer {
    id: u32,
    subsurface: wl_subsurface::WlSubsurface,
    surface: wl_surface::WlSurface,
    viewport: Option<WpViewport>,
    rect: Rect,
    content: Option<LayerContent>,
    /// Device size the painted buffer was drawn at.
    painted: (u32, u32),
    buffer: Option<Buffer>,
    mapped: bool,
}

enum Kind {
    Window,
    Overlay {
        layers: Vec<Layer>,
        input_region: InputRegion,
        root_attached: bool,
    },
}

struct Surface {
    kind: Kind,
    window: Window,
    viewport: Option<WpViewport>,
    fractional: Option<WpFractionalScaleV1>,
    /// Integer scale reported by the compositor, and the fractional one if
    /// that protocol is in use.
    int_scale: i32,
    frac_scale: Option<f64>,
    size: (u32, u32),
    margin: u32,
    configured: bool,
    geometry_dirty: bool,
    frame_pending: bool,
    /// A pass should run as soon as possible.
    needs_pass: bool,
    /// The last pass could not present; repaint on the next frame callback.
    needs_paint: bool,
    animating: bool,
    wake_at: Option<Instant>,
    buffers: Vec<Buffer>,
    input: Input,
    press_serial: u32,
    last_pass: Option<Instant>,
    /// Shortest allowed gap between animation frames on this surface.
    min_frame: Duration,
}

impl Surface {
    fn scale(&self) -> f64 {
        self.frac_scale.unwrap_or(self.int_scale.max(1) as f64)
    }

    fn wl(&self) -> &wl_surface::WlSurface {
        self.window.wl_surface()
    }
}

/// User data for `wl_keyboard`.
struct KeyboardData;
/// User data for per-surface fractional scale objects.
struct FractionalData(wl_surface::WlSurface);
/// User data for protocol objects whose events (if any) we do not need.
struct Quiet;

pub struct Wl {
    conn: Connection,
    qh: QueueHandle<Wl>,
    registry_state: RegistryState,
    output_state: OutputState,
    seat_state: SeatState,
    compositor: CompositorState,
    subcompositor: Option<SubcompositorState>,
    xdg: XdgShell,
    shm: Shm,
    viewporter: Option<WpViewporter>,
    fractional_manager: Option<WpFractionalScaleManagerV1>,
    activation: Option<ActivationState>,
    pool: SlotPool,
    /// Tiny pool of 1x1 buffers, one per solid colour ever used.
    solid_pool: Option<RawPool>,
    solids: HashMap<Color, wl_buffer::WlBuffer>,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<ThemedPointer>,
    cursor_shown: Option<CursorIcon>,
    wl_keyboard: Option<wl_keyboard::WlKeyboard>,
    keyboard: keyboard::KeyboardState,
    surfaces: HashMap<SurfaceId, Surface>,
    by_wl: HashMap<ObjectId, SurfaceId>,
    next_id: SurfaceId,
    pointer_focus: Option<SurfaceId>,
    keyboard_focus: Option<SurfaceId>,
    /// Serial of the most recent button press or key event, for requests
    /// that must prove they follow user input.
    last_serial: u32,
    pub events: VecDeque<(SurfaceId, Event)>,
    start: Instant,
    ping: Ping,
    stats: PassStats,
}

/// Pass counters for `HEARTKELP_TRACE`.
struct PassStats {
    passes: u32,
    busy: Duration,
    since: Instant,
}

impl Wl {
    /// Connect to the compositor named by `WAYLAND_DISPLAY`.
    pub fn connect() -> Result<(Wl, EventLoop<'static, Wl>), Box<dyn std::error::Error>> {
        let conn = Connection::connect_to_env()?;
        let (globals, event_queue) = registry_queue_init::<Wl>(&conn)?;
        let qh = event_queue.handle();
        let event_loop: EventLoop<Wl> = EventLoop::try_new()?;
        WaylandSource::new(conn.clone(), event_queue)
            .insert(event_loop.handle())
            .map_err(|e| format!("cannot watch the Wayland socket: {e}"))?;

        // Lets other threads wake the loop; the app drains its own channels.
        let (ping, ping_source) = make_ping()?;
        event_loop
            .handle()
            .insert_source(ping_source, |_, _, _| {})
            .map_err(|e| format!("cannot register the wake source: {e}"))?;

        let compositor = CompositorState::bind(&globals, &qh)?;
        let subcompositor =
            SubcompositorState::bind(compositor.wl_compositor().clone(), &globals, &qh).ok();
        let xdg = XdgShell::bind(&globals, &qh)?;
        let shm = Shm::bind(&globals, &qh)?;
        let viewporter = globals.bind::<WpViewporter, _, _>(&qh, 1..=1, Quiet).ok();
        let fractional_manager = if viewporter.is_some() {
            globals
                .bind::<WpFractionalScaleManagerV1, _, _>(&qh, 1..=1, Quiet)
                .ok()
        } else {
            None
        };
        let activation = ActivationState::bind(&globals, &qh).ok();
        let pool = SlotPool::new(256 * 1024, &shm)?;

        let wl = Wl {
            registry_state: RegistryState::new(&globals),
            output_state: OutputState::new(&globals, &qh),
            seat_state: SeatState::new(&globals, &qh),
            compositor,
            subcompositor,
            xdg,
            shm,
            viewporter,
            fractional_manager,
            activation,
            pool,
            solid_pool: None,
            solids: HashMap::new(),
            seat: None,
            pointer: None,
            cursor_shown: None,
            wl_keyboard: None,
            keyboard: keyboard::KeyboardState::default(),
            surfaces: HashMap::new(),
            by_wl: HashMap::new(),
            next_id: 1,
            pointer_focus: None,
            keyboard_focus: None,
            last_serial: 0,
            events: VecDeque::new(),
            start: Instant::now(),
            ping,
            stats: PassStats {
                passes: 0,
                busy: Duration::ZERO,
                since: Instant::now(),
            },
            conn,
            qh,
        };
        Ok((wl, event_loop))
    }

    /// A handle other threads use to wake the event loop.
    pub fn waker(&self) -> Ping {
        self.ping.clone()
    }

    pub fn now(&self) -> f64 {
        self.start.elapsed().as_secs_f64()
    }

    /// Whether overlays (layered, see-through surfaces) are available.
    pub fn supports_overlays(&self) -> bool {
        self.viewporter.is_some() && self.subcompositor.is_some()
    }

    // --- Surfaces ---------------------------------------------------------

    fn new_surface(
        &mut self,
        window: Window,
        kind: Kind,
        size: (u32, u32),
        margin: u32,
    ) -> SurfaceId {
        let id = self.next_id;
        self.next_id += 1;
        let wl_surface = window.wl_surface().clone();
        let viewport = self
            .viewporter
            .as_ref()
            .map(|v| v.get_viewport(&wl_surface, &self.qh, Quiet));
        let fractional = self.fractional_manager.as_ref().map(|m| {
            m.get_fractional_scale(&wl_surface, &self.qh, FractionalData(wl_surface.clone()))
        });
        self.by_wl.insert(wl_surface.id(), id);
        self.surfaces.insert(
            id,
            Surface {
                kind,
                window,
                viewport,
                fractional,
                int_scale: 1,
                frac_scale: None,
                size,
                margin,
                configured: false,
                geometry_dirty: true,
                frame_pending: false,
                needs_pass: true,
                needs_paint: false,
                animating: false,
                wake_at: None,
                buffers: Vec::new(),
                input: Input::default(),
                press_serial: 0,
                last_pass: None,
                min_frame: Duration::from_secs_f64(FRAME_SLACK / 60.0),
            },
        );
        id
    }

    /// Create a fixed-size window. It appears once the compositor has
    /// configured it and the first pass has drawn.
    pub fn create_window(&mut self, opts: WindowOptions) -> SurfaceId {
        let surface = self.compositor.create_surface(&self.qh);
        let window = self
            .xdg
            .create_window(surface, WindowDecorations::RequestClient, &self.qh);
        window.set_title(opts.title);
        window.set_app_id(APP_ID);
        window.set_min_size(Some(opts.size));
        window.set_max_size(Some(opts.size));
        window.commit();
        let id = self.new_surface(window, Kind::Window, opts.size, opts.margin);
        self.request_activation(id);
        id
    }

    /// Create a see-through overlay covering the work area. Its size
    /// arrives later as [`Event::OverlayReady`].
    pub fn create_overlay(&mut self, title: &str) -> Option<SurfaceId> {
        if !self.supports_overlays() {
            return None;
        }
        let surface = self.compositor.create_surface(&self.qh);
        let window = self
            .xdg
            .create_window(surface, WindowDecorations::RequestClient, &self.qh);
        window.set_title(title);
        window.set_app_id(APP_ID);
        // Maximized, not fullscreen: compositors must hide everything behind
        // a fullscreen surface (xdg-shell says so), which would turn a
        // see-through overlay into a black screen.
        window.set_maximized();
        window.commit();
        let kind = Kind::Overlay {
            layers: Vec::new(),
            input_region: InputRegion::Full,
            root_attached: false,
        };
        let id = self.new_surface(window, kind, (0, 0), 0);
        self.request_activation(id);
        Some(id)
    }

    /// Ask the compositor to focus a surface we just created in response to
    /// user input.
    fn request_activation(&mut self, id: SurfaceId) {
        let (Some(activation), Some(seat)) = (&self.activation, &self.seat) else {
            return;
        };
        if self.last_serial == 0 {
            return;
        }
        let Some(s) = self.surfaces.get(&id) else {
            return;
        };
        activation.request_token(
            &self.qh,
            RequestData {
                seat_and_serial: Some((seat.clone(), self.last_serial)),
                surface: self
                    .pointer_focus
                    .and_then(|p| self.surfaces.get(&p))
                    .map(|p| p.wl().clone()),
                app_id: Some(APP_ID.to_owned()),
                udata: s.wl().clone(),
            },
        );
    }

    pub fn destroy(&mut self, id: SurfaceId) {
        let Some(mut s) = self.surfaces.remove(&id) else {
            return;
        };
        self.by_wl.remove(&s.wl().id());
        if let Kind::Overlay { layers, .. } = &mut s.kind {
            for layer in layers.drain(..) {
                destroy_layer(layer);
            }
        }
        if let Some(v) = s.viewport.take() {
            v.destroy();
        }
        if let Some(f) = s.fractional.take() {
            f.destroy();
        }
        if self.pointer_focus == Some(id) {
            self.pointer_focus = None;
        }
        if self.keyboard_focus == Some(id) {
            self.keyboard_focus = None;
        }
        self.events.retain(|(sid, _)| *sid != id);
        // Dropping the last `Window` handle destroys the toplevel.
    }

    pub fn exists(&self, id: SurfaceId) -> bool {
        self.surfaces.contains_key(&id)
    }

    /// Resize a window's content. Takes effect with the next presented frame.
    pub fn set_window_size(&mut self, id: SurfaceId, size: (u32, u32)) {
        let Some(s) = self.surfaces.get_mut(&id) else {
            return;
        };
        if s.size == size {
            return;
        }
        s.size = size;
        s.geometry_dirty = true;
        s.needs_pass = true;
        s.buffers.clear();
        s.window.set_min_size(Some(size));
        s.window.set_max_size(Some(size));
    }

    pub fn set_title(&mut self, id: SurfaceId, title: &str) {
        if let Some(s) = self.surfaces.get(&id) {
            s.window.set_title(title);
        }
    }

    /// Schedule a pass for `id` on the next loop iteration.
    pub fn request_frame(&mut self, id: SurfaceId) {
        if let Some(s) = self.surfaces.get_mut(&id) {
            s.needs_pass = true;
        }
    }

    pub fn is_focused(&self, id: SurfaceId) -> bool {
        self.keyboard_focus == Some(id)
    }

    /// Name and logical geometry of the output a surface is on (the first
    /// one, if it spans several).
    pub fn output_of(&self, id: SurfaceId) -> Option<OutputGeometry> {
        let s = self.surfaces.get(&id)?;
        let data = s.wl().data::<sctk::compositor::SurfaceData<()>>()?;
        let output = data
            .outputs()
            .next()
            .or_else(|| self.output_state.outputs().next())?;
        self.output_geometry(&output)
    }

    /// Every connected output.
    pub fn outputs(&self) -> Vec<OutputGeometry> {
        self.output_state
            .outputs()
            .filter_map(|o| self.output_geometry(&o))
            .collect()
    }

    fn output_geometry(&self, output: &wl_output::WlOutput) -> Option<OutputGeometry> {
        let info = self.output_state.info(output)?;
        let scale = info.scale_factor.max(1);
        let mode = info.modes.iter().find(|m| m.current).map(|m| m.dimensions);
        let position = info.logical_position.unwrap_or(info.location);
        // The size in the units surfaces are measured in. Mutter's default
        // (non-fractional) layout reports device pixels as the xdg-output
        // "logical" size while still scaling surfaces by the integer
        // factor, so that case is recognised and divided out.
        let size = match (info.logical_size, mode) {
            (Some(logical), Some(m)) if scale > 1 && logical == m => (m.0 / scale, m.1 / scale),
            (Some(logical), _) => logical,
            (None, Some(m)) => (m.0 / scale, m.1 / scale),
            (None, None) => (0, 0),
        };
        Some(OutputGeometry {
            name: info.name.clone().unwrap_or_default(),
            position,
            size,
            pixel_size: mode.unwrap_or((size.0 * scale, size.1 * scale)),
            refresh_mhz: info
                .modes
                .iter()
                .find(|m| m.current)
                .map(|m| m.refresh_rate)
                .unwrap_or(60_000),
        })
    }

    // --- Loop integration ---------------------------------------------------

    /// How long the event loop may sleep before something is due.
    pub fn timeout(&self) -> Option<Duration> {
        let now = Instant::now();
        let mut next: Option<Instant> = self.keyboard.next_repeat();
        for s in self.surfaces.values() {
            if s.configured && s.needs_pass {
                return Some(Duration::ZERO);
            }
            if let Some(at) = s.wake_at {
                next = Some(next.map_or(at, |n| n.min(at)));
            }
        }
        next.map(|at| at.saturating_duration_since(now))
    }

    /// Run every due pass and present what can be presented.
    pub fn pump(&mut self, driver: &mut dyn Driver) {
        let now = Instant::now();

        // Key repeat for the focused surface.
        let repeats = self.keyboard.take_repeats(now);
        if !repeats.is_empty() {
            let mods = self.keyboard.mods();
            if let Some(s) = self
                .keyboard_focus
                .and_then(|id| self.surfaces.get_mut(&id))
            {
                for code in repeats {
                    if let Some(key) = self.keyboard.translate(code) {
                        s.input.keys.push(KeyPress {
                            key,
                            mods,
                            repeat: true,
                        });
                        s.needs_pass = true;
                    }
                }
            }
        }

        let due: Vec<SurfaceId> = self
            .surfaces
            .iter_mut()
            .filter_map(|(id, s)| {
                if s.wake_at.is_some_and(|at| at <= now) {
                    s.wake_at = None;
                    s.needs_pass = true;
                }
                (s.configured && s.needs_pass).then_some(*id)
            })
            .collect();

        for id in due {
            let Some(mut s) = self.surfaces.remove(&id) else {
                continue;
            };
            let started = Instant::now();
            self.pass(id, &mut s, driver, now);
            self.surfaces.insert(id, s);
            if crate::tracing() {
                self.stats.passes += 1;
                self.stats.busy += started.elapsed();
            }
        }
        if crate::tracing() && now.duration_since(self.stats.since) >= Duration::from_secs(1) {
            if self.stats.passes > 0 {
                crate::trace!(
                    "{} passes/s, {:.2} ms each",
                    self.stats.passes,
                    self.stats.busy.as_secs_f64() * 1e3 / self.stats.passes as f64
                );
            }
            self.stats = PassStats {
                passes: 0,
                busy: Duration::ZERO,
                since: now,
            };
        }
        let _ = self.conn.flush();
    }

    fn pass(&mut self, id: SurfaceId, s: &mut Surface, driver: &mut dyn Driver, now: Instant) {
        s.needs_pass = false;
        // Follow the refresh rate of whichever output the surface is on.
        let refresh = s
            .wl()
            .data::<sctk::compositor::SurfaceData<()>>()
            .and_then(|d| d.outputs().next())
            .and_then(|o| self.output_state.info(&o))
            .and_then(|i| i.modes.iter().find(|m| m.current).map(|m| m.refresh_rate))
            .filter(|mhz| *mhz > 0)
            .unwrap_or(60_000);
        s.min_frame = Duration::from_secs_f64(FRAME_SLACK * 1000.0 / refresh as f64);
        s.input.time = self.start.elapsed().as_secs_f64();
        s.input.dt = s
            .last_pass
            .map_or(0.0, |t| now.duration_since(t).as_secs_f32())
            .min(0.25);
        s.input.mods = self.keyboard.mods();
        s.last_pass = Some(now);

        let scale = s.scale();
        let can_present = !s.frame_pending;
        let is_overlay = matches!(s.kind, Kind::Overlay { .. });

        let out = if is_overlay || !can_present {
            // Overlays never paint their root; windows that cannot present
            // still need the pass for its input handling.
            let mut frame = Frame {
                canvas: Canvas::null(scale as f32),
                size: (s.size.0 as f32, s.size.1 as f32),
                scale: scale as f32,
                input: &s.input,
                out: FrameOut::default(),
            };
            driver.frame(id, &mut frame);
            if !is_overlay {
                s.needs_paint = true;
            }
            frame.out
        } else {
            self.paint_window(id, s, driver, scale)
        };

        if is_overlay {
            if can_present {
                self.present_overlay(id, s, driver, &out, scale);
            } else {
                s.needs_paint = true;
            }
        }

        // Edge-triggered input has been consumed.
        s.input.pressed = 0;
        s.input.released = 0;
        s.input.scroll = 0.0;
        s.input.keys.clear();

        if self.pointer_focus == Some(id) {
            let icon = out.cursor.unwrap_or(CursorIcon::Default);
            if self.cursor_shown != Some(icon)
                && let Some(pointer) = &self.pointer
                && pointer.set_cursor(&self.conn, icon).is_ok()
            {
                self.cursor_shown = Some(icon);
            }
        }
        if out.start_move
            && let Some(seat) = &self.seat
        {
            s.window.move_(seat, s.press_serial);
            // The compositor takes over the pointer; we will not see
            // the release.
            s.input.down = 0;
        }
        if let Some(size) = out.resize
            && s.size != size
            && matches!(s.kind, Kind::Window)
        {
            s.size = size;
            s.geometry_dirty = true;
            s.needs_pass = true;
            s.buffers.clear();
            s.window.set_min_size(Some(size));
            s.window.set_max_size(Some(size));
        }
        s.animating = false;
        match out.repaint_in {
            Some(t) if t <= 1.0 / 120.0 => {
                s.animating = true;
                // If no frame callback is outstanding there is nothing to
                // wait for; run again right away.
                if !s.frame_pending {
                    s.needs_pass = true;
                }
            }
            Some(t) => {
                let at = now + Duration::from_secs_f32(t);
                s.wake_at = Some(s.wake_at.map_or(at, |w| w.min(at)));
            }
            None => {}
        }
    }

    fn paint_window(
        &mut self,
        id: SurfaceId,
        s: &mut Surface,
        driver: &mut dyn Driver,
        scale: f64,
    ) -> FrameOut {
        let total = (s.size.0 + 2 * s.margin, s.size.1 + 2 * s.margin);
        let (bw, bh) = device_size(total, scale);
        let Some(index) = acquire_buffer(&mut self.pool, &mut s.buffers, bw, bh) else {
            // Every buffer is still with the compositor: run the logic now
            // and paint on the next frame callback.
            let mut frame = Frame {
                canvas: Canvas::null(scale as f32),
                size: (s.size.0 as f32, s.size.1 as f32),
                scale: scale as f32,
                input: &s.input,
                out: FrameOut::default(),
            };
            driver.frame(id, &mut frame);
            s.needs_paint = true;
            return frame.out;
        };

        let out = {
            let data = s.buffers[index]
                .canvas(&mut self.pool)
                .expect("buffer was just acquired");
            let mut canvas = Canvas::new(data, bw, bh, scale as f32);
            canvas.clear(Color::TRANSPARENT);
            canvas.set_origin(pt(s.margin as f32, s.margin as f32));
            let mut frame = Frame {
                canvas,
                size: (s.size.0 as f32, s.size.1 as f32),
                scale: scale as f32,
                input: &s.input,
                out: FrameOut::default(),
            };
            driver.frame(id, &mut frame);
            frame.out
        };

        let surface = s.wl().clone();
        if s.geometry_dirty {
            s.geometry_dirty = false;
            s.window
                .set_window_geometry(s.margin, s.margin, s.size.0, s.size.1);
            if let Ok(region) = Region::new(&self.compositor) {
                region.add(
                    s.margin as i32,
                    s.margin as i32,
                    s.size.0 as i32,
                    s.size.1 as i32,
                );
                surface.set_input_region(Some(region.wl_region()));
            }
        }
        apply_scale(
            &surface,
            s.viewport.as_ref(),
            s.frac_scale.is_some(),
            s.int_scale,
            total,
        );
        if s.buffers[index].attach_to(&surface).is_ok() {
            surface.damage_buffer(0, 0, bw as i32, bh as i32);
            surface.frame(&self.qh, FrameCallbackData(surface.clone()));
            surface.commit();
            s.frame_pending = true;
            s.needs_paint = false;
        }
        out
    }

    fn present_overlay(
        &mut self,
        id: SurfaceId,
        s: &mut Surface,
        driver: &mut dyn Driver,
        out: &FrameOut,
        scale: f64,
    ) {
        let Some(sub) = self.subcompositor.as_ref() else {
            return;
        };
        let root = s.wl().clone();
        let size = s.size;
        let Kind::Overlay {
            layers,
            input_region,
            root_attached,
        } = &mut s.kind
        else {
            return;
        };

        // Drop layers that are no longer declared.
        let mut i = 0;
        while i < layers.len() {
            if out.layers.iter().any(|spec| spec.id == layers[i].id) {
                i += 1;
            } else {
                destroy_layer(layers.remove(i));
            }
        }

        let mut below: Option<wl_surface::WlSurface> = None;
        for spec in &out.layers {
            let index = match layers.iter().position(|l| l.id == spec.id) {
                Some(i) => i,
                None => {
                    let (subsurface, surface) = sub.create_subsurface(root.clone(), &self.qh);
                    // Layers never take input; the root sees every event in
                    // one coordinate space.
                    if let Ok(region) = Region::new(&self.compositor) {
                        surface.set_input_region(Some(region.wl_region()));
                    }
                    if let Some(prev) = &below {
                        subsurface.place_above(prev);
                    }
                    let viewport = self
                        .viewporter
                        .as_ref()
                        .map(|v| v.get_viewport(&surface, &self.qh, Quiet));
                    layers.push(Layer {
                        id: spec.id,
                        subsurface,
                        surface,
                        viewport,
                        rect: Rect::ZERO,
                        content: None,
                        painted: (0, 0),
                        buffer: None,
                        mapped: false,
                    });
                    layers.len() - 1
                }
            };
            let layer = &mut layers[index];
            below = Some(layer.surface.clone());

            let r = spec.rect.round();
            if r.w < 1.0 || r.h < 1.0 {
                if layer.mapped {
                    layer.surface.attach(None, 0, 0);
                    layer.surface.commit();
                    layer.mapped = false;
                    layer.content = None;
                }
                continue;
            }
            let mut changed = !layer.mapped;
            if layer.rect != r {
                layer.subsurface.set_position(r.x as i32, r.y as i32);
                if let Some(v) = &layer.viewport {
                    v.set_destination(r.w as i32, r.h as i32);
                }
                changed = true;
            }
            match &spec.content {
                LayerContent::Solid(color) => {
                    if (layer.content.as_ref() != Some(&spec.content) || !layer.mapped)
                        && let Some(buffer) = solid_buffer(
                            &mut self.solid_pool,
                            &mut self.solids,
                            &self.shm,
                            &self.qh,
                            *color,
                        )
                    {
                        layer.surface.attach(Some(&buffer), 0, 0);
                        layer.surface.damage_buffer(0, 0, 1, 1);
                        layer.buffer = None;
                        changed = true;
                    }
                }
                LayerContent::Paint { .. } => {
                    let device = device_size((r.w as u32, r.h as u32), scale);
                    if layer.content.as_ref() != Some(&spec.content)
                        || layer.painted != device
                        || !layer.mapped
                    {
                        let stride = device.0 as i32 * 4;
                        if let Ok((buffer, data)) = self.pool.create_buffer(
                            device.0 as i32,
                            device.1 as i32,
                            stride,
                            wl_shm::Format::Argb8888,
                        ) {
                            let mut canvas = Canvas::new(data, device.0, device.1, scale as f32);
                            canvas.clear(Color::TRANSPARENT);
                            driver.paint_layer(id, spec.id, &mut canvas, (r.w, r.h));
                            if buffer.attach_to(&layer.surface).is_ok() {
                                layer
                                    .surface
                                    .damage_buffer(0, 0, device.0 as i32, device.1 as i32);
                                // Keep the buffer alive until it is replaced.
                                layer.buffer = Some(buffer);
                                layer.painted = device;
                                changed = true;
                            }
                        }
                    }
                }
            }
            layer.rect = r;
            layer.content = Some(spec.content.clone());
            if changed {
                layer.surface.commit();
                layer.mapped = true;
            }
        }

        // The root carries no pixels of its own: one transparent texel
        // stretched over the whole surface gives it an extent for input.
        if !*root_attached {
            if let Some(buffer) = solid_buffer(
                &mut self.solid_pool,
                &mut self.solids,
                &self.shm,
                &self.qh,
                Color::TRANSPARENT,
            ) {
                root.attach(Some(&buffer), 0, 0);
                root.damage_buffer(0, 0, 1, 1);
                *root_attached = true;
            }
            if let Some(v) = &s.viewport {
                v.set_destination(size.0 as i32, size.1 as i32);
            }
            s.window.set_window_geometry(0, 0, size.0, size.1);
            s.geometry_dirty = true;
        }
        if let Some(region) = &out.input_region
            && (region != input_region || s.geometry_dirty)
        {
            *input_region = region.clone();
            s.geometry_dirty = true;
        }
        if s.geometry_dirty {
            s.geometry_dirty = false;
            if let Ok(region) = Region::new(&self.compositor) {
                match input_region {
                    InputRegion::None => {}
                    InputRegion::Full => region.add(0, 0, size.0 as i32, size.1 as i32),
                    InputRegion::Rects(rects) => {
                        for r in rects {
                            let r = r.round();
                            region.add(r.x as i32, r.y as i32, r.w as i32, r.h as i32);
                        }
                    }
                }
                root.set_input_region(Some(region.wl_region()));
            }
        }
        // Subsurface state is latched by this commit, so every layer change
        // above lands in the same compositor frame.
        root.frame(&self.qh, FrameCallbackData(root.clone()));
        root.commit();
        s.frame_pending = true;
        s.needs_paint = false;
    }

    fn id_of(&self, surface: &wl_surface::WlSurface) -> Option<SurfaceId> {
        self.by_wl.get(&surface.id()).copied()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OutputGeometry {
    /// Connector name, e.g. `DP-3`.
    pub name: String,
    /// Logical position and size in the compositor's global space.
    pub position: (i32, i32),
    pub size: (i32, i32),
    pub pixel_size: (i32, i32),
    pub refresh_mhz: i32,
}

fn device_size(logical: (u32, u32), scale: f64) -> (u32, u32) {
    (
        ((logical.0 as f64 * scale).round() as u32).max(1),
        ((logical.1 as f64 * scale).round() as u32).max(1),
    )
}

/// Tell the compositor how the buffer maps to the surface.
fn apply_scale(
    surface: &wl_surface::WlSurface,
    viewport: Option<&WpViewport>,
    fractional: bool,
    int_scale: i32,
    logical: (u32, u32),
) {
    match viewport {
        Some(v) if fractional => {
            surface.set_buffer_scale(1);
            v.set_destination(logical.0 as i32, logical.1 as i32);
        }
        _ => surface.set_buffer_scale(int_scale.max(1)),
    }
}

/// Find (or create) a buffer of the right size that the compositor is not
/// currently holding. Returns its index in `buffers`.
fn acquire_buffer(pool: &mut SlotPool, buffers: &mut Vec<Buffer>, w: u32, h: u32) -> Option<usize> {
    let stride = w as i32 * 4;
    buffers.retain(|b| b.stride() == stride && b.height() == h as i32);
    if let Some(i) = (0..buffers.len()).find(|&i| buffers[i].canvas(pool).is_some()) {
        return Some(i);
    }
    if buffers.len() >= 3 {
        return None;
    }
    let (buffer, _) = pool
        .create_buffer(w as i32, h as i32, stride, wl_shm::Format::Argb8888)
        .ok()?;
    buffers.push(buffer);
    Some(buffers.len() - 1)
}

/// A shared 1x1 buffer of `color`. These live for the whole session and may
/// be attached to any number of surfaces at once; their pixels never change.
fn solid_buffer(
    pool: &mut Option<RawPool>,
    solids: &mut HashMap<Color, wl_buffer::WlBuffer>,
    shm: &Shm,
    qh: &QueueHandle<Wl>,
    color: Color,
) -> Option<wl_buffer::WlBuffer> {
    if let Some(b) = solids.get(&color) {
        return Some(b.clone());
    }
    const CAPACITY: usize = 4096;
    if pool.is_none() {
        *pool = RawPool::new(CAPACITY, shm).ok();
    }
    let pool = pool.as_mut()?;
    let offset = solids.len() * 4;
    if offset + 4 > CAPACITY {
        return None;
    }
    pool.mmap()[offset..offset + 4].copy_from_slice(&color.premul_bgra());
    let buffer = pool.create_buffer(offset as i32, 1, 1, 4, wl_shm::Format::Argb8888, Quiet, qh);
    solids.insert(color, buffer.clone());
    Some(buffer)
}

fn destroy_layer(layer: Layer) {
    if let Some(v) = layer.viewport {
        v.destroy();
    }
    layer.subsurface.destroy();
    layer.surface.destroy();
}

// --- sctk handlers ------------------------------------------------------------

impl CompositorHandler for Wl {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if let Some(s) = self
            .id_of(surface)
            .and_then(|id| self.surfaces.get_mut(&id))
            && s.int_scale != factor
        {
            s.int_scale = factor;
            s.buffers.clear();
            s.needs_pass = true;
            if let Kind::Overlay { layers, .. } = &mut s.kind {
                for l in layers {
                    l.painted = (0, 0);
                }
            }
        }
    }

    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        if let Some(s) = self
            .id_of(surface)
            .and_then(|id| self.surfaces.get_mut(&id))
        {
            s.frame_pending = false;
            if s.needs_paint {
                s.needs_pass = true;
            } else if s.animating {
                // Frame callbacks normally pace animation, but a compositor
                // with no real display behind it may answer instantly.
                // Never animate faster than the display refreshes.
                let earliest = s.last_pass.map_or(Instant::now(), |t| t + s.min_frame);
                if earliest <= Instant::now() {
                    s.needs_pass = true;
                } else {
                    s.wake_at = Some(s.wake_at.map_or(earliest, |w| w.min(earliest)));
                }
            }
        }
    }

    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for Wl {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for Wl {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, window: &Window) {
        if let Some(id) = self.id_of(window.wl_surface()) {
            self.events.push_back((id, Event::CloseRequested));
        }
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        window: &Window,
        configure: WindowConfigure,
        _serial: u32,
    ) {
        let Some(id) = self.id_of(window.wl_surface()) else {
            return;
        };
        let Some(s) = self.surfaces.get_mut(&id) else {
            return;
        };
        s.configured = true;
        s.needs_pass = true;
        if let Kind::Overlay { root_attached, .. } = &mut s.kind
            && let (Some(w), Some(h)) = configure.new_size
        {
            let size = (w.get(), h.get());
            if s.size != size {
                s.size = size;
                *root_attached = false;
                self.events.push_back((
                    id,
                    Event::OverlayReady {
                        size: (size.0 as f32, size.1 as f32),
                    },
                ));
            }
        }
    }
}

impl ActivationHandler for Wl {
    type RequestUdata = wl_surface::WlSurface;

    fn new_token(&mut self, token: String, data: &RequestData<Self::RequestUdata>) {
        if let Some(activation) = &self.activation {
            activation.activate::<Wl>(&data.udata, token);
        }
    }
}

impl SeatHandler for Wl {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        self.seat.get_or_insert_with(|| seat.clone());
        match capability {
            Capability::Pointer if self.pointer.is_none() => {
                let cursor_surface = self.compositor.create_surface(qh);
                self.pointer = self
                    .seat_state
                    .get_pointer_with_theme::<Wl, ()>(
                        qh,
                        &seat,
                        self.shm.wl_shm(),
                        cursor_surface,
                        ThemeSpec::System,
                    )
                    .ok();
            }
            Capability::Keyboard if self.wl_keyboard.is_none() => {
                self.wl_keyboard = Some(seat.get_keyboard(qh, KeyboardData));
            }
            _ => {}
        }
    }

    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        match capability {
            Capability::Pointer => {
                self.pointer = None;
                self.pointer_focus = None;
            }
            Capability::Keyboard => {
                if let Some(k) = self.wl_keyboard.take() {
                    k.release();
                }
                self.keyboard.clear_held();
            }
            _ => {}
        }
    }

    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

fn button_bit(button: u32) -> u8 {
    match button {
        0x110 => BTN_LEFT,
        0x111 => BTN_RIGHT,
        0x112 => BTN_MIDDLE,
        _ => 0,
    }
}

impl PointerHandler for Wl {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            let Some(id) = self.id_of(&event.surface) else {
                continue;
            };
            let Some(s) = self.surfaces.get_mut(&id) else {
                continue;
            };
            // Surface-local → content-local.
            let pos = pt(
                event.position.0 as f32 - s.margin as f32,
                event.position.1 as f32 - s.margin as f32,
            );
            s.needs_pass = true;
            if !matches!(event.kind, PointerEventKind::Motion { .. }) {
                crate::trace!(
                    "pointer {:?} on surface {id} at {:.0},{:.0}",
                    event.kind,
                    pos.x,
                    pos.y
                );
            }
            match event.kind {
                PointerEventKind::Enter { .. } => {
                    s.input.pointer = Some(pos);
                    self.pointer_focus = Some(id);
                    // The cursor must be set again on every enter.
                    self.cursor_shown = None;
                }
                PointerEventKind::Leave { .. } => {
                    s.input.pointer = None;
                    if self.pointer_focus == Some(id) {
                        self.pointer_focus = None;
                    }
                }
                PointerEventKind::Motion { .. } => {
                    s.input.pointer = Some(pos);
                }
                PointerEventKind::Press { button, serial, .. } => {
                    let bit = button_bit(button);
                    s.input.pointer = Some(pos);
                    s.input.down |= bit;
                    s.input.pressed |= bit;
                    s.press_serial = serial;
                    self.last_serial = serial;
                    if bit == BTN_LEFT {
                        s.input.press_pos = Some(pos);
                    }
                }
                PointerEventKind::Release { button, .. } => {
                    let bit = button_bit(button);
                    s.input.pointer = Some(pos);
                    s.input.down &= !bit;
                    s.input.released |= bit;
                }
                PointerEventKind::Axis { vertical, .. } => {
                    s.input.scroll += if vertical.discrete != 0 {
                        vertical.discrete as f32
                    } else {
                        vertical.absolute as f32 / 15.0
                    };
                }
            }
        }
    }
}

impl ShmHandler for Wl {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Wl {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    sctk::registry_handlers![OutputState, SeatState];
}

sctk::delegate_registry!(Wl);
sctk::delegate_dispatch2!(Wl);

// --- Our own protocol objects -------------------------------------------------

impl Dispatch2<wl_keyboard::WlKeyboard, Wl> for KeyboardData {
    fn event(
        &self,
        wl: &mut Wl,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        match event {
            wl_keyboard::Event::Keymap { format, fd, size } => {
                if format == WEnum::Value(wl_keyboard::KeymapFormat::XkbV1) {
                    wl.keyboard.set_keymap(fd, size);
                }
            }
            wl_keyboard::Event::Enter { surface, .. } => {
                if let Some(id) = wl.id_of(&surface) {
                    wl.keyboard_focus = Some(id);
                    if let Some(s) = wl.surfaces.get_mut(&id) {
                        s.input.focused = true;
                        s.needs_pass = true;
                    }
                }
            }
            wl_keyboard::Event::Leave { .. } => {
                wl.keyboard.clear_held();
                if let Some(s) = wl
                    .keyboard_focus
                    .take()
                    .and_then(|id| wl.surfaces.get_mut(&id))
                {
                    s.input.focused = false;
                    s.needs_pass = true;
                }
            }
            wl_keyboard::Event::Key {
                key, state, serial, ..
            } => {
                let pressed = state == WEnum::Value(wl_keyboard::KeyState::Pressed);
                wl.keyboard.key_event(key, pressed);
                if !pressed {
                    return;
                }
                wl.last_serial = serial;
                let mods = wl.keyboard.mods();
                let Some(translated) = wl.keyboard.translate(key) else {
                    return;
                };
                if let Some(s) = wl.keyboard_focus.and_then(|id| wl.surfaces.get_mut(&id)) {
                    s.input.keys.push(KeyPress {
                        key: translated,
                        mods,
                        repeat: false,
                    });
                    s.needs_pass = true;
                }
            }
            wl_keyboard::Event::Modifiers {
                mods_depressed,
                mods_latched,
                mods_locked,
                group,
                ..
            } => {
                wl.keyboard
                    .update_modifiers(mods_depressed, mods_latched, mods_locked, group);
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                wl.keyboard.set_repeat(rate, delay);
            }
            _ => {}
        }
    }
}

impl Dispatch2<WpFractionalScaleV1, Wl> for FractionalData {
    fn event(
        &self,
        wl: &mut Wl,
        _: &WpFractionalScaleV1,
        event: wp_fractional_scale_v1::Event,
        _: &Connection,
        _: &QueueHandle<Wl>,
    ) {
        if let wp_fractional_scale_v1::Event::PreferredScale { scale } = event {
            let scale = scale as f64 / 120.0;
            if let Some(s) = wl.id_of(&self.0).and_then(|id| wl.surfaces.get_mut(&id))
                && s.frac_scale != Some(scale)
            {
                s.frac_scale = Some(scale);
                s.buffers.clear();
                s.needs_pass = true;
                if let Kind::Overlay { layers, .. } = &mut s.kind {
                    for l in layers {
                        l.painted = (0, 0);
                    }
                }
            }
        }
    }
}

impl<I: Proxy> Dispatch2<I, Wl> for Quiet {
    fn event(&self, _: &mut Wl, _: &I, _: I::Event, _: &Connection, _: &QueueHandle<Wl>) {}
}
