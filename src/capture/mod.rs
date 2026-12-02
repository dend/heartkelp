//! Recording: session → PipeWire stream → frame store.
//!
//! ```text
//!   capture thread     opens the session, supervises, owns shutdown
//!   pipewire thread    copies rows out of shared buffers, paces frames
//!        │  bounded channel (back-pressure, never unbounded memory)
//!   writer thread      delta + LZ4, appends to the scratch file
//! ```
//!
//! The UI thread only ever touches the [`Recorder`] handle: a clock, a few
//! atomics, and a command channel. Nothing here blocks it.

pub mod session;
pub mod store;
pub mod stream;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

pub use session::Target;
pub use store::{Clip, ClipReader};
pub use stream::{Clock, Stats};

use store::ClipWriter;
pub use stream::RawFrame;
use stream::{StreamEvent, StreamParams};

/// Frames queued between the PipeWire thread and the writer. Small on
/// purpose: if the writer cannot keep up, frames are skipped rather than
/// piling up in memory.
const QUEUE_DEPTH: usize = 3;

pub struct Request {
    pub target: Target,
    pub fps: u32,
    pub show_cursor: bool,
    pub restore_token: Option<String>,
}

#[derive(Debug)]
pub enum Event {
    /// The stream is live; frames will be `width` x `height` pixels.
    Ready {
        width: u32,
        height: u32,
        provider: &'static str,
    },
    /// A portal token to persist so the next session needs no dialog.
    RestoreToken(String),
    /// The cast was stopped from outside the app (desktop indicator).
    Ended,
    Finished(Arc<Clip>),
    Failed(String),
}

enum Command {
    Stop,
    Cancel,
}

/// Handle to a recording in progress.
pub struct Recorder {
    pub clock: Arc<Clock>,
    pub stats: Arc<Stats>,
    commands: Sender<Command>,
    finished: bool,
}

impl Recorder {
    /// Begin opening a session. Returns at once; progress arrives as
    /// [`Event`]s on `events`, and `wake` is called after each one.
    ///
    /// Frames are not recorded until [`begin`](Self::begin): the stream
    /// warms up in the background (during a countdown, say) so that
    /// recording starts on the exact frame it is asked to.
    pub fn start(
        request: Request,
        events: Sender<Event>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> Recorder {
        let clock = Arc::new(Clock::default());
        let stats = Arc::new(Stats::default());
        let (commands, command_rx) = mpsc::channel();
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
        let (c, s) = (clock.clone(), stats.clone());
        let spawned = std::thread::Builder::new().name("capture".into()).spawn({
            let events = events.clone();
            let wake = wake.clone();
            move || supervise(request, c, s, command_rx, events, wake)
        });
        if let Err(e) = spawned {
            let _ = events.send(Event::Failed(format!(
                "cannot start the capture thread: {e}"
            )));
            wake();
        }
        Recorder {
            clock,
            stats,
            commands,
            finished: false,
        }
    }

    /// Start the recording clock. The frame on screen right now becomes
    /// frame zero.
    pub fn begin(&self) {
        self.clock.start();
    }

    pub fn pause(&self) {
        self.clock.pause();
    }

    pub fn resume(&self) {
        self.clock.resume();
    }

    /// Stop and keep the result: an [`Event::Finished`] follows.
    pub fn stop(&mut self) {
        if !self.finished {
            self.finished = true;
            self.clock.stop();
            let _ = self.commands.send(Command::Stop);
        }
    }

    /// Stop and throw the recording away.
    pub fn cancel(&mut self) {
        if !self.finished {
            self.finished = true;
            self.clock.stop();
            let _ = self.commands.send(Command::Cancel);
        }
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.cancel();
    }
}

fn supervise(
    request: Request,
    clock: Arc<Clock>,
    stats: Arc<Stats>,
    commands: Receiver<Command>,
    events: Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
) {
    let send = |event: Event| {
        let _ = events.send(event);
        wake();
    };

    let fps = request.fps;
    let mut session = match session::open(session::SessionRequest {
        target: request.target,
        show_cursor: request.show_cursor,
        restore_token: request.restore_token,
    }) {
        Ok(s) => s,
        Err(e) => return send(Event::Failed(e)),
    };
    // A command may already be waiting if the user backed out while the
    // session (or its consent dialog) was opening.
    if let Ok(Command::Stop | Command::Cancel) = commands.try_recv() {
        return;
    }
    if let Some(token) = session.restore_token.clone() {
        send(Event::RestoreToken(token));
    }
    let provider = session.provider;

    let stop = Arc::new(AtomicBool::new(false));
    let (frame_tx, frame_rx) = mpsc::sync_channel::<RawFrame>(QUEUE_DEPTH);
    let (recycle_tx, recycle_rx) = mpsc::channel::<Vec<u8>>();
    let (stream_tx, stream_rx) = mpsc::channel::<StreamEvent>();
    let outcome: Arc<Mutex<Option<Result<ClipWriter, String>>>> = Arc::new(Mutex::new(None));

    let writer = std::thread::Builder::new()
        .name("capture-writer".into())
        .spawn({
            let stats = stats.clone();
            let outcome = outcome.clone();
            move || {
                let result = write_frames(frame_rx, recycle_tx, &stats);
                *outcome.lock().unwrap() = Some(result);
            }
        });
    let pipewire = std::thread::Builder::new()
        .name("capture-pipewire".into())
        .spawn({
            let params = StreamParams {
                node_id: session.node_id,
                remote: session.remote.take(),
                crop: session.crop,
                fps,
            };
            let (clock, stats, stop) = (clock.clone(), stats.clone(), stop.clone());
            move || stream::run(params, clock, stats, stop, frame_tx, recycle_rx, stream_tx)
        });
    let (Ok(writer), Ok(pipewire)) = (writer, pipewire) else {
        return send(Event::Failed("cannot start capture threads".into()));
    };

    // Supervise until told to stop or the stream fails.
    let mut keep = true;
    let mut failure: Option<String> = None;
    loop {
        // Stream events and UI commands are both rare; a short poll keeps
        // this simple without holding anything up.
        match stream_rx.recv_timeout(std::time::Duration::from_millis(20)) {
            Ok(StreamEvent::Ready { width, height }) => send(Event::Ready {
                width,
                height,
                provider,
            }),
            Ok(StreamEvent::Ended) => send(Event::Ended),
            Ok(StreamEvent::Error(e)) => {
                failure = Some(e);
                break;
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                failure.get_or_insert_with(|| "the capture stream stopped unexpectedly".into());
                break;
            }
        }
        match commands.try_recv() {
            Ok(Command::Stop) => break,
            Ok(Command::Cancel) | Err(mpsc::TryRecvError::Disconnected) => {
                keep = false;
                break;
            }
            Err(mpsc::TryRecvError::Empty) => {}
        }
    }

    // Shut down in dependency order: the stream stops and drops its frame
    // sender, which lets the writer drain and finish.
    let duration = clock.stop();
    stop.store(true, Ordering::Release);
    let _ = pipewire.join();
    let _ = writer.join();
    drop(session);

    let written = outcome.lock().unwrap().take();
    if !keep {
        return;
    }
    match (failure, written) {
        (_, Some(Ok(writer))) if !writer.is_empty() => match writer.finish(duration) {
            Ok(clip) => send(Event::Finished(Arc::new(clip))),
            Err(e) => send(Event::Failed(format!(
                "could not finish the recording: {e}"
            ))),
        },
        (Some(e), _) => send(Event::Failed(e)),
        (None, Some(Err(e))) => send(Event::Failed(e)),
        (None, _) => send(Event::Failed("No frames were captured".into())),
    }
}

fn write_frames(
    frames: Receiver<RawFrame>,
    recycle: Sender<Vec<u8>>,
    stats: &Stats,
) -> Result<ClipWriter, String> {
    let mut writer: Option<ClipWriter> = None;
    let mut error: Option<String> = None;
    for frame in frames {
        if error.is_none() {
            let result = match &mut writer {
                Some(w) => w.push(&frame.data, frame.pts),
                None => ClipWriter::create(frame.width, frame.height).and_then(|mut w| {
                    w.push(&frame.data, frame.pts)?;
                    writer = Some(w);
                    Ok(())
                }),
            };
            match result {
                Ok(()) => {
                    if let Some(w) = &writer {
                        stats.frames.store(w.len() as u32, Ordering::Relaxed);
                        stats.bytes.store(w.bytes(), Ordering::Relaxed);
                    }
                }
                // Keep draining so the stream thread never blocks; report
                // once at the end.
                Err(e) => error = Some(format!("could not write the recording: {e}")),
            }
        }
        let _ = recycle.send(frame.data);
    }
    match (writer, error) {
        (_, Some(e)) => Err(e),
        (Some(w), None) => Ok(w),
        (None, None) => Err("No frames were captured".into()),
    }
}

/// Grab a single frame of `target` without any user-visible prompt.
///
/// Only the compositor's own API is used, so this fails (rather than
/// opening a consent dialog) where that API does not exist.
pub fn grab_frame(target: Target, timeout: std::time::Duration) -> Result<RawFrame, String> {
    let mut session = session::open_mutter(&session::SessionRequest {
        target,
        show_cursor: false,
        restore_token: None,
    })?;
    let clock = Arc::new(Clock::default());
    // With the clock already running the first delivered frame is emitted
    // immediately.
    clock.start();
    let stop = Arc::new(AtomicBool::new(false));
    let (frame_tx, frame_rx) = mpsc::sync_channel::<RawFrame>(1);
    let (_recycle_tx, recycle_rx) = mpsc::channel::<Vec<u8>>();
    let (stream_tx, _stream_rx) = mpsc::channel::<StreamEvent>();
    let params = StreamParams {
        node_id: session.node_id,
        remote: session.remote.take(),
        crop: session.crop,
        fps: 30,
    };
    let thread = std::thread::Builder::new()
        .name("grab-frame".into())
        .spawn({
            let (clock, stop) = (clock.clone(), stop.clone());
            move || {
                stream::run(
                    params,
                    clock,
                    Arc::new(Stats::default()),
                    stop,
                    frame_tx,
                    recycle_rx,
                    stream_tx,
                )
            }
        })
        .map_err(|e| e.to_string())?;
    let frame = frame_rx
        .recv_timeout(timeout)
        .map_err(|_| "no frame arrived in time".to_string());
    stop.store(true, Ordering::Release);
    // Unblock the stream if it is waiting to hand over another frame.
    drop(frame_rx);
    let _ = thread.join();
    drop(session);
    frame
}
