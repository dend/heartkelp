//! PipeWire consumer: screen-cast node → paced raw frames.
//!
//! # Pacing
//!
//! Screen-cast delivery is damage-driven. Nothing arrives while the screen
//! is still, and when it is busy frames come at whatever rate the
//! compositor chooses. Two naive designs both lose information:
//!
//! - "accept a frame if enough time has passed, else drop it" drops the
//!   *last* frame of a burst, so the recording ends up showing stale
//!   content for as long as the screen then stays still;
//! - letting the compositor throttle for us has the same failure inside
//!   the compositor, plus aliasing against the display refresh.
//!
//! So this module never drops the newest frame. Every delivered frame
//! replaces a single *held* frame (a plain row copy — the process callback
//! stays cheap), and held frames are emitted on a fixed schedule of slots,
//! `1/fps` apart, by whichever comes first: the next delivery or a
//! millisecond-scale timer. Output is evenly paced at the target rate, and
//! the final state of every burst always makes it into the recording, at
//! the time it actually became visible to within one slot.
//!
//! The same held frame is what makes starting and resuming exact: frames
//! that arrive while the recording clock is not running are kept (not
//! recorded), so the first recorded frame is the screen as it was at the
//! instant the clock started, even if nothing on it changes afterwards.

use std::cell::RefCell;
use std::os::fd::OwnedFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use pipewire as pw;
use pw::spa;

/// One captured frame: tightly packed BGRx rows.
pub struct RawFrame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub pts: f64,
}

/// Part of the stream to keep, as fractions of the full frame. Fractions
/// (rather than pixels) because the stream's pixel size is only known once
/// the format has been negotiated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Crop {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

pub struct StreamParams {
    pub node_id: u32,
    /// Portal sessions hand out a private PipeWire connection; compositor
    /// sessions publish their node on the user's default one.
    pub remote: Option<OwnedFd>,
    pub crop: Option<Crop>,
    pub fps: u32,
}

#[derive(Debug)]
pub enum StreamEvent {
    /// Format negotiated; frames will be `width` x `height`.
    Ready {
        width: u32,
        height: u32,
    },
    /// The stream ended without us asking (the compositor closed it).
    Ended,
    Error(String),
}

/// The recording clock. Counts only time spent actually recording, so
/// pauses vanish from the result instead of becoming frozen stretches.
#[derive(Default)]
pub struct Clock {
    inner: Mutex<ClockInner>,
}

#[derive(Default)]
struct ClockInner {
    started: Option<Instant>,
    paused_at: Option<Instant>,
    paused_total: Duration,
    stopped: Option<f64>,
}

impl ClockInner {
    fn elapsed(&self, now: Instant) -> f64 {
        if let Some(t) = self.stopped {
            return t;
        }
        let Some(start) = self.started else {
            return 0.0;
        };
        let end = self.paused_at.unwrap_or(now);
        end.saturating_duration_since(start)
            .saturating_sub(self.paused_total)
            .as_secs_f64()
    }
}

impl Clock {
    pub fn start(&self) {
        let mut c = self.inner.lock().unwrap();
        if c.started.is_none() {
            c.started = Some(Instant::now());
        }
    }

    pub fn pause(&self) {
        let mut c = self.inner.lock().unwrap();
        if c.started.is_some() && c.paused_at.is_none() && c.stopped.is_none() {
            c.paused_at = Some(Instant::now());
        }
    }

    pub fn resume(&self) {
        let mut c = self.inner.lock().unwrap();
        if let Some(at) = c.paused_at.take() {
            c.paused_total += at.elapsed();
        }
    }

    /// Freeze the clock for good and return the final duration.
    pub fn stop(&self) -> f64 {
        let mut c = self.inner.lock().unwrap();
        let t = c.elapsed(Instant::now());
        c.stopped = Some(t);
        t
    }

    pub fn is_started(&self) -> bool {
        self.inner.lock().unwrap().started.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.inner.lock().unwrap().paused_at.is_some()
    }

    /// Recording time so far; frozen while paused and after stopping.
    pub fn elapsed(&self) -> f64 {
        self.inner.lock().unwrap().elapsed(Instant::now())
    }

    /// Timestamp for a frame emitted right now, or `None` when frames must
    /// not be recorded (not started, paused, stopped).
    pub fn pts(&self) -> Option<f64> {
        let c = self.inner.lock().unwrap();
        if c.started.is_none() || c.paused_at.is_some() || c.stopped.is_some() {
            return None;
        }
        Some(c.elapsed(Instant::now()))
    }
}

/// Counters shared with the UI.
#[derive(Default)]
pub struct Stats {
    pub frames: AtomicU32,
    /// Frames the writer could not keep up with.
    pub dropped: AtomicU32,
    pub bytes: AtomicU64,
}

/// Emission schedule: one slot every `interval` seconds.
struct Pacer {
    interval: f64,
    next_slot: f64,
}

impl Pacer {
    fn new(fps: u32) -> Pacer {
        Pacer {
            interval: 1.0 / fps.clamp(1, 240) as f64,
            next_slot: 0.0,
        }
    }

    /// Whether a frame may be emitted at time `pts`. A quarter-interval of
    /// slack absorbs timer and delivery jitter without letting two frames
    /// share a slot.
    fn due(&self, pts: f64) -> bool {
        pts >= self.next_slot - self.interval * 0.25
    }

    fn advance(&mut self, pts: f64) {
        self.next_slot += self.interval;
        // After a stall or a pause, re-anchor instead of bursting to catch up.
        if self.next_slot <= pts {
            self.next_slot = pts + self.interval;
        }
    }
}

struct Shared {
    /// Negotiated stream size in pixels.
    size: (u32, u32),
    crop: Option<Crop>,
    held: Option<RawFrame>,
    pacer: Pacer,
    clock: Arc<Clock>,
    stats: Arc<Stats>,
    frames: SyncSender<RawFrame>,
    recycled: Receiver<Vec<u8>>,
    events: Sender<StreamEvent>,
    was_streaming: bool,
    failed: bool,
}

impl Shared {
    /// Pixel rectangle to copy out of a `width` x `height` frame.
    fn crop_rect(&self, width: usize, height: usize) -> (usize, usize, usize, usize) {
        match self.crop {
            None => (0, 0, width, height),
            Some(c) => {
                let x = ((c.x * width as f64).round() as usize).min(width.saturating_sub(1));
                let y = ((c.y * height as f64).round() as usize).min(height.saturating_sub(1));
                let w = ((c.w * width as f64).round() as usize).clamp(1, width - x);
                let h = ((c.h * height as f64).round() as usize).clamp(1, height - y);
                (x, y, w, h)
            }
        }
    }

    /// Hand the held frame to the writer if its slot has come.
    fn emit_if_due(&mut self) {
        if self.held.is_none() {
            return;
        }
        let Some(pts) = self.clock.pts() else { return };
        if !self.pacer.due(pts) {
            return;
        }
        let mut frame = self.held.take().unwrap();
        frame.pts = pts;
        match self.frames.try_send(frame) {
            Ok(()) => self.pacer.advance(pts),
            Err(TrySendError::Full(frame)) => {
                // Writer is behind. Keep the frame: the next tick retries,
                // and a newer delivery simply replaces it.
                self.held = Some(frame);
                self.stats.dropped.fetch_add(1, Ordering::Relaxed);
                self.pacer.advance(pts);
            }
            Err(TrySendError::Disconnected(_)) => self.failed = true,
        }
    }

    /// The final state of the screen always belongs in the recording.
    fn flush_final(&mut self, duration: f64) {
        if let Some(mut frame) = self.held.take() {
            frame.pts = duration;
            let _ = self.frames.try_send(frame);
        }
    }
}

/// Run the capture until `stop` is set. Blocks; meant for its own thread.
pub fn run(
    params: StreamParams,
    clock: Arc<Clock>,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    frames: SyncSender<RawFrame>,
    recycled: Receiver<Vec<u8>>,
    events: Sender<StreamEvent>,
) {
    let events_err = events.clone();
    if let Err(e) = run_inner(params, clock, stats, stop, frames, recycled, events) {
        let _ = events_err.send(StreamEvent::Error(e));
    }
}

fn run_inner(
    params: StreamParams,
    clock: Arc<Clock>,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    frames: SyncSender<RawFrame>,
    recycled: Receiver<Vec<u8>>,
    events: Sender<StreamEvent>,
) -> Result<(), String> {
    pw::init();
    let mainloop =
        pw::main_loop::MainLoopBox::new(None).map_err(|e| format!("PipeWire main loop: {e}"))?;
    let context = pw::context::ContextBox::new(mainloop.loop_(), None)
        .map_err(|e| format!("PipeWire context: {e}"))?;
    let core = match params.remote {
        Some(fd) => context.connect_fd(fd, None),
        None => context.connect(None),
    }
    .map_err(|e| format!("cannot connect to PipeWire: {e}"))?;

    let stream = pw::stream::StreamBox::new(
        &core,
        "heartkelp-capture",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )
    .map_err(|e| format!("PipeWire stream: {e}"))?;

    let shared = Rc::new(RefCell::new(Shared {
        size: (0, 0),
        crop: params.crop,
        held: None,
        pacer: Pacer::new(params.fps),
        clock: clock.clone(),
        stats,
        frames,
        recycled,
        events,
        was_streaming: false,
        failed: false,
    }));

    let _listener = stream
        .add_local_listener_with_user_data(shared.clone())
        .state_changed(|_stream, shared, old, new| {
            crate::trace!("stream state {old:?} -> {new:?}");
            let mut s = shared.borrow_mut();
            match new {
                pw::stream::StreamState::Streaming => s.was_streaming = true,
                pw::stream::StreamState::Error(e) => {
                    s.failed = true;
                    let _ = s
                        .events
                        .send(StreamEvent::Error(format!("PipeWire stream error: {e}")));
                }
                pw::stream::StreamState::Unconnected | pw::stream::StreamState::Paused
                    // Once we have been streaming, falling back means the
                    // producer went away: the user stopped the cast from
                    // the desktop's own indicator.
                    if s.was_streaming => {
                        s.was_streaming = false;
                        let _ = s.events.send(StreamEvent::Ended);
                    }
                _ => {}
            }
        })
        .param_changed(|_stream, shared, id, param| {
            let Some(param) = param else { return };
            if id != spa::param::ParamType::Format.as_raw() {
                return;
            }
            let Ok((media_type, media_subtype)) = spa::param::format_utils::parse_format(param)
            else {
                return;
            };
            if media_type != spa::param::format::MediaType::Video
                || media_subtype != spa::param::format::MediaSubtype::Raw
            {
                return;
            }
            let mut info = spa::param::video::VideoInfoRaw::new();
            if info.parse(param).is_ok() {
                let mut s = shared.borrow_mut();
                s.size = (info.size().width, info.size().height);
                // A new format invalidates anything held from the old one.
                s.held = None;
                let (_, _, w, h) = s.crop_rect(s.size.0 as usize, s.size.1 as usize);
                let _ = s.events.send(StreamEvent::Ready {
                    width: w as u32,
                    height: h as u32,
                });
            }
        })
        .process(|stream, shared| {
            // Always dequeue: dropping the buffer hands it back to PipeWire,
            // so every early return below still recycles it.
            let Some(mut buffer) = stream.dequeue_buffer() else {
                return;
            };
            let mut s = shared.borrow_mut();
            let datas = buffer.datas_mut();
            let Some(data) = datas.first_mut() else {
                return;
            };
            let chunk = data.chunk();
            let stride = chunk.stride();
            if stride <= 0 || chunk.size() == 0 {
                return;
            }
            let stride = stride as usize;
            // Rows can be padded, so sizes come from the negotiated format,
            // never from stride arithmetic.
            let (width, height) = (s.size.0 as usize, s.size.1 as usize);
            if width == 0 || height == 0 {
                return;
            }
            let Some(src) = data.data() else { return };
            let (cx, cy, cw, ch) = s.crop_rect(width, height);
            if (cy + ch - 1) * stride + (cx + cw) * 4 > src.len() {
                return;
            }

            // Reuse the buffer of the frame being replaced, else a recycled
            // one from the writer, else allocate.
            let mut pixels = match s.held.take() {
                Some(frame) => frame.data,
                None => s.recycled.try_recv().unwrap_or_default(),
            };
            pixels.resize(cw * ch * 4, 0);
            // Row copies only. Anything per-pixel here would stall buffer
            // recycling and make the compositor drop frames at the source.
            for row in 0..ch {
                let from = (cy + row) * stride + cx * 4;
                pixels[row * cw * 4..(row + 1) * cw * 4].copy_from_slice(&src[from..from + cw * 4]);
            }
            s.held = Some(RawFrame {
                data: pixels,
                width: cw as u32,
                height: ch as u32,
                pts: 0.0,
            });
            s.emit_if_due();
        })
        .register()
        .map_err(|e| format!("PipeWire listener: {e}"))?;

    let pod_bytes = format_pod()?;
    // SAFETY: `PodSerializer` produced a well-formed pod; `Pod` is a
    // transparent wrapper over `spa_pod`; the bytes outlive `connect`.
    let pod = unsafe { &*(pod_bytes.as_ptr() as *const spa::pod::Pod) };
    stream
        .connect(
            spa::utils::Direction::Input,
            Some(params.node_id),
            pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
            &mut [pod],
        )
        .map_err(|e| format!("cannot connect to the screen-cast stream: {e}"))?;

    // One timer drives slot emission between deliveries and notices `stop`.
    // SAFETY: the main loop outlives the timer (dropped first, below) and the
    // callback runs on this thread inside `run()`.
    let loop_ptr = &*mainloop as *const pw::main_loop::MainLoop;
    let timer_shared = shared.clone();
    let timer = mainloop.loop_().add_timer(move |_| {
        let mut s = timer_shared.borrow_mut();
        let stopping = stop.load(Ordering::Acquire);
        if stopping {
            let duration = s.clock.elapsed();
            s.flush_final(duration);
        } else {
            s.emit_if_due();
        }
        if stopping || s.failed {
            unsafe { (*loop_ptr).quit() };
        }
    });
    let tick = Duration::from_millis(4);
    timer.update_timer(Some(tick), Some(tick));

    mainloop.run();

    drop(timer);
    drop(_listener);
    drop(stream);
    Ok(())
}

/// Offer BGRx at a variable frame rate. The max-rate range is left wide
/// open: pacing is done here (see the module docs), and compositor-side
/// throttles have been measured to alias against the display refresh.
fn format_pod() -> Result<Vec<u8>, String> {
    use spa::param::format::FormatProperties as P;
    use spa::pod::{ChoiceValue, Object, Property, PropertyFlags, Value};
    use spa::utils::{Choice, ChoiceEnum, ChoiceFlags, Fraction, Id};

    let prop = |key: P, value: Value| Property {
        key: key.as_raw(),
        flags: PropertyFlags::empty(),
        value,
    };
    let object = Value::Object(Object {
        type_: spa::utils::SpaTypes::ObjectParamFormat.as_raw(),
        id: spa::param::ParamType::EnumFormat.as_raw(),
        properties: vec![
            prop(
                P::MediaType,
                Value::Id(Id(spa::param::format::MediaType::Video.as_raw())),
            ),
            prop(
                P::MediaSubtype,
                Value::Id(Id(spa::param::format::MediaSubtype::Raw.as_raw())),
            ),
            prop(
                P::VideoFormat,
                Value::Id(Id(spa::param::video::VideoFormat::BGRx.as_raw())),
            ),
            prop(
                P::VideoFramerate,
                Value::Fraction(Fraction { num: 0, denom: 1 }),
            ),
            prop(
                P::VideoMaxFramerate,
                Value::Choice(ChoiceValue::Fraction(Choice(
                    ChoiceFlags::empty(),
                    ChoiceEnum::Range {
                        default: Fraction {
                            num: 1000,
                            denom: 1,
                        },
                        min: Fraction { num: 1, denom: 1 },
                        max: Fraction {
                            num: 1000,
                            denom: 1,
                        },
                    },
                ))),
            ),
        ],
    });
    spa::pod::serialize::PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &object)
        .map(|(cursor, _)| cursor.into_inner())
        .map_err(|e| format!("cannot build the format request: {e:?}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pacer_emits_one_frame_per_slot_from_faster_delivery() {
        // 60 Hz delivery, 30 fps target: exactly every other frame.
        let mut p = Pacer::new(30);
        let mut emitted = Vec::new();
        for i in 0..120 {
            let t = i as f64 / 60.0;
            if p.due(t) {
                emitted.push(t);
                p.advance(t);
            }
        }
        assert_eq!(emitted.len(), 60);
        for pair in emitted.windows(2) {
            assert!((pair[1] - pair[0] - 1.0 / 30.0).abs() < 1e-9);
        }
    }

    #[test]
    fn pacer_tolerates_jitter_and_does_not_alias() {
        // Delivery at 59.95 Hz against a 30 fps target must not fall to 20 fps.
        let mut p = Pacer::new(30);
        let mut n = 0;
        for i in 0..600 {
            let t = i as f64 / 59.95 + if i % 2 == 0 { 0.0008 } else { -0.0008 };
            if p.due(t) {
                n += 1;
                p.advance(t);
            }
        }
        let fps = n as f64 / (600.0 / 59.95);
        assert!((fps - 30.0).abs() < 0.5, "paced at {fps:.2} fps");
    }

    #[test]
    fn pacer_reanchors_after_a_gap() {
        let mut p = Pacer::new(10);
        assert!(p.due(0.0));
        p.advance(0.0);
        // Five seconds of nothing, then activity: one frame, not fifty.
        assert!(p.due(5.0));
        p.advance(5.0);
        assert!(!p.due(5.01));
        assert!(p.due(5.1));
    }

    #[test]
    fn clock_excludes_paused_time() {
        let clock = Clock::default();
        assert_eq!(clock.pts(), None);
        clock.start();
        std::thread::sleep(Duration::from_millis(30));
        clock.pause();
        assert_eq!(clock.pts(), None);
        let frozen = clock.elapsed();
        std::thread::sleep(Duration::from_millis(40));
        assert!((clock.elapsed() - frozen).abs() < 1e-9);
        clock.resume();
        let t = clock.pts().unwrap();
        assert!(t >= frozen && t < frozen + 0.02, "{t} vs {frozen}");
        let end = clock.stop();
        std::thread::sleep(Duration::from_millis(10));
        assert_eq!(clock.elapsed(), end);
        assert_eq!(clock.pts(), None);
    }
}
