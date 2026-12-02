//! Export: the edited recording, written out as GIF, WebP, MP4 or WebM.
//!
//! Every format runs the same pipeline. A [`Plan`] decides which source
//! frames are shown when; each is read from the clip, run through the
//! compositor (crop, redactions, background) and handed to a [`Sink`],
//! which is the only format-specific part:
//!
//! | format | encoder                         | timing        |
//! |--------|---------------------------------|---------------|
//! | GIF    | gifski (built in)               | per frame     |
//! | WebP   | libwebp (built in)              | per frame     |
//! | MP4    | H.264 via ffmpeg or GStreamer   | constant rate |
//! | WebM   | VP9 via ffmpeg or GStreamer     | constant rate |
//!
//! Frames are produced one at a time, so memory stays flat for any length
//! (WebP excepted: libwebp assembles the file in memory, so the compressed
//! animation is held until the end). Output goes to a `.part` file that is
//! renamed only on success: a failed or cancelled export never leaves a
//! broken file under the real name.

mod gif;
pub mod tools;
mod video;
mod webp;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::capture::{Clip, ClipReader};
use crate::compose::{self, Composer, Target};
use crate::config::Quality;
use crate::edit::Edit;

pub use tools::Tools;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Format {
    #[default]
    Gif,
    Mp4,
    Webm,
    Webp,
}

impl Format {
    pub const ALL: [Format; 4] = [Format::Gif, Format::Mp4, Format::Webm, Format::Webp];

    pub fn label(self) -> &'static str {
        match self {
            Format::Gif => "GIF",
            Format::Mp4 => "MP4",
            Format::Webm => "WebM",
            Format::Webp => "WebP",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Gif => "gif",
            Format::Mp4 => "mp4",
            Format::Webm => "webm",
            Format::Webp => "webp",
        }
    }

    /// Video containers: constant frame rate, even dimensions.
    pub fn is_video(self) -> bool {
        matches!(self, Format::Mp4 | Format::Webm)
    }
}

pub struct Settings {
    pub clip: Arc<Clip>,
    pub edit: Edit,
    pub format: Format,
    /// Output size as a percentage of the composed size.
    pub scale_percent: u32,
    /// Frames per second: the rate for video, the ceiling for GIF and WebP.
    pub fps: u32,
    pub quality: Quality,
    pub dir: PathBuf,
    pub tools: Arc<Tools>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Starting,
    Encoding,
    /// All frames are in; the encoder is flushing and closing the file.
    Finishing,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Progress {
    Running {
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
        frames: usize,
        format: Format,
    },
    Cancelled,
    Failed(String),
}

pub struct Job {
    cancel: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Job {
    /// Ask the export to stop. It reports `Cancelled` once it has.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    /// Stop the export and wait until it has cleaned up after itself, so
    /// that no half-written file outlives the app.
    pub fn finish(mut self) {
        self.cancel();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Which source frames are shown, and when (seconds from the start of the
/// output).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub frames: Vec<(usize, f64)>,
    pub duration: f64,
}

/// Sample the trimmed range on a grid of `fps` ticks.
///
/// Sampling (rather than "keep a frame if enough time has passed") means
/// the last change before a pause is never lost: whatever is on screen at a
/// tick is what that tick shows. With `constant` every tick is emitted;
/// otherwise a tick is only emitted when the picture changed, and the
/// timestamps carry the pauses.
pub fn plan(clip: &Clip, trim: (f64, f64), fps: u32, constant: bool) -> Plan {
    let start = trim.0.max(0.0);
    let end = trim.1.min(clip.duration).max(start);
    let duration = end - start;
    let mut frames = Vec::new();
    if clip.frames.is_empty() || duration <= 0.0 {
        return Plan {
            frames,
            duration: 0.0,
        };
    }
    let step = 1.0 / fps.clamp(1, 120) as f64;
    let ticks = ((duration / step) - 1e-6).ceil().max(1.0) as usize;
    for k in 0..ticks {
        let t = k as f64 * step;
        let index = clip.index_at(start + t);
        if constant || frames.last().is_none_or(|(last, _)| *last != index) {
            frames.push((index, t));
        }
    }
    Plan { frames, duration }
}

/// Pixel size of the export for these settings.
pub fn output_size(clip: &Clip, edit: &Edit, scale_percent: u32, format: Format) -> (u32, u32) {
    let scale = scale_percent.clamp(1, 100) as f64 / 100.0;
    compose::layout(
        (clip.width, clip.height),
        edit,
        Target::Scale(scale),
        format.is_video(),
    )
    .out
}

/// `heartkelp_YYYY-MM-DD_HH-MM-SS.ext` in `dir`, in local time, never
/// clobbering an existing file.
pub fn output_path(dir: &Path, extension: &str) -> PathBuf {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    // SAFETY: `localtime_r` fills the zeroed struct we hand it.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        let t = secs as libc::time_t;
        libc::localtime_r(&t, &mut tm);
        tm
    };
    let stem = format!(
        "heartkelp_{:04}-{:02}-{:02}_{:02}-{:02}-{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    );
    let mut path = dir.join(format!("{stem}.{extension}"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}_{n}.{extension}"));
        n += 1;
    }
    path
}

/// Shared between the export thread and whatever threads an encoder runs:
/// counts finished frames, carries the cancel flag, and throttles updates.
pub(crate) struct Reporter {
    total: usize,
    done: AtomicUsize,
    bytes: AtomicU64,
    phase: AtomicU8,
    cancel: Arc<AtomicBool>,
    notify: Arc<dyn Fn(Progress) + Send + Sync>,
    last: Mutex<Instant>,
}

impl Reporter {
    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Acquire)
    }

    pub(crate) fn frame_done(&self) {
        self.done.fetch_add(1, Ordering::Relaxed);
        self.emit(false);
    }

    pub(crate) fn set_bytes(&self, bytes: u64) {
        self.bytes.store(bytes, Ordering::Relaxed);
    }

    fn set_phase(&self, phase: Phase) {
        self.phase.store(phase as u8, Ordering::Relaxed);
        self.emit(true);
    }

    fn emit(&self, force: bool) {
        // About thirty updates a second is all a progress display can use.
        {
            let mut last = self.last.lock().unwrap();
            if !force && last.elapsed().as_millis() < 33 {
                return;
            }
            *last = Instant::now();
        }
        let phase = match self.phase.load(Ordering::Relaxed) {
            0 => Phase::Starting,
            1 => Phase::Encoding,
            _ => Phase::Finishing,
        };
        (self.notify)(Progress::Running {
            phase,
            done: self.done.load(Ordering::Relaxed).min(self.total),
            total: self.total,
            bytes: self.bytes.load(Ordering::Relaxed),
        });
    }
}

/// A format's encoder. Created and driven on the export thread.
pub(crate) trait Sink {
    /// Encode one composed frame (opaque BGRx) shown from time `t`.
    fn push(&mut self, bgrx: &[u8], t: f64) -> Result<(), String>;
    /// Flush and close. `end` is the output's total duration.
    fn finish(self: Box<Self>, end: f64) -> Result<(), String>;
}

/// Start exporting on a background thread. `notify` is called from worker
/// threads with progress and, last, exactly one of `Done`, `Cancelled` or
/// `Failed`.
pub fn start(settings: Settings, notify: impl Fn(Progress) + Send + Sync + 'static) -> Job {
    let cancel = Arc::new(AtomicBool::new(false));
    let notify: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(notify);
    let mut job = Job {
        cancel: cancel.clone(),
        thread: None,
    };
    let spawned = std::thread::Builder::new().name("export".into()).spawn({
        let notify = notify.clone();
        move || {
            let outcome = run(settings, cancel.clone(), notify.clone());
            notify(match outcome {
                Ok(done) => done,
                Err(_) if cancel.load(Ordering::Acquire) => Progress::Cancelled,
                Err(e) => Progress::Failed(e),
            });
        }
    });
    match spawned {
        Ok(thread) => job.thread = Some(thread),
        Err(e) => notify(Progress::Failed(format!(
            "Cannot start the export thread: {e}"
        ))),
    }
    job
}

fn run(
    settings: Settings,
    cancel: Arc<AtomicBool>,
    notify: Arc<dyn Fn(Progress) + Send + Sync>,
) -> Result<Progress, String> {
    let started = Instant::now();
    let Settings {
        clip,
        edit,
        format,
        scale_percent,
        fps,
        quality,
        dir,
        tools,
    } = settings;
    let plan = plan(&clip, edit.trim, fps, format.is_video());
    if plan.frames.is_empty() {
        return Err("Nothing to export".into());
    }
    let scale = scale_percent.clamp(1, 100) as f64 / 100.0;
    let mut composer = Composer::new(
        (clip.width, clip.height),
        &edit,
        Target::Scale(scale),
        format.is_video(),
    );
    let (width, height) = composer.layout().out;

    std::fs::create_dir_all(&dir).map_err(|e| format!("Cannot create {}: {e}", dir.display()))?;
    let path = output_path(&dir, format.extension());
    let partial = PathBuf::from(format!("{}.part", path.display()));

    let reporter = Arc::new(Reporter {
        total: plan.frames.len(),
        done: AtomicUsize::new(0),
        bytes: AtomicU64::new(0),
        phase: AtomicU8::new(Phase::Starting as u8),
        cancel: cancel.clone(),
        notify,
        last: Mutex::new(Instant::now()),
    });
    reporter.emit(true);

    let mut encode = || -> Result<(), String> {
        let mut sink: Box<dyn Sink> = match format {
            Format::Gif => Box::new(gif::GifSink::new(
                &partial,
                width,
                height,
                quality,
                &plan,
                reporter.clone(),
            )?),
            Format::Webp => Box::new(webp::WebpSink::new(
                &partial,
                width,
                height,
                quality,
                reporter.clone(),
            )?),
            Format::Mp4 | Format::Webm => Box::new(video::VideoSink::new(
                &tools,
                format,
                &partial,
                width,
                height,
                fps,
                quality,
                reporter.clone(),
            )?),
        };
        reporter.set_phase(Phase::Encoding);
        let mut reader = ClipReader::new(clip.clone());
        let mut composed = Vec::new();
        let mut current = None;
        for (index, t) in &plan.frames {
            if reporter.cancelled() {
                return Err("cancelled".into());
            }
            // Constant-rate formats repeat frames; compose each only once.
            if current != Some(*index) {
                let frame = reader
                    .get(*index)
                    .map_err(|e| format!("Cannot read the recording: {e}"))?;
                composer.render(frame, &mut composed);
                current = Some(*index);
            }
            sink.push(&composed, *t)?;
        }
        reporter.set_phase(Phase::Finishing);
        sink.finish(plan.duration)
    };

    let result = encode();
    if result.is_err() || cancel.load(Ordering::Acquire) {
        let _ = std::fs::remove_file(&partial);
        return Err(result.err().unwrap_or_else(|| "cancelled".into()));
    }
    std::fs::rename(&partial, &path).map_err(|e| format!("Cannot save {}: {e}", path.display()))?;
    let bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Ok(Progress::Done {
        path,
        bytes,
        seconds: started.elapsed().as_secs_f64(),
        size: (width, height),
        frames: plan.frames.len(),
        format,
    })
}

/// `1.2 MB`, `340 KB`, `12 B`.
pub fn format_bytes(bytes: u64) -> String {
    if bytes >= 1_000_000 {
        format!("{:.1} MB", bytes as f64 / 1e6)
    } else if bytes >= 1_000 {
        format!("{:.0} KB", bytes as f64 / 1e3)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::store::ClipWriter;
    use crate::edit::{FrameStyle, PxRect, Zone, ZoneStyle};

    /// `count` distinct frames, 0.1 s apart; duration `count * 0.1`.
    fn clip(count: u32, w: u32, h: u32) -> Arc<Clip> {
        let mut writer = ClipWriter::create(w, h).unwrap();
        for n in 0..count {
            let mut f = vec![0u8; (w * h * 4) as usize];
            for (i, px) in f.chunks_exact_mut(4).enumerate() {
                let x = i as u32 % w;
                px[0] = if x == n % w { 255 } else { 20 };
                px[1] = (n * 6) as u8;
                px[2] = 90;
            }
            writer.push(&f, n as f64 * 0.1).unwrap();
        }
        Arc::new(writer.finish(count as f64 * 0.1).unwrap())
    }

    fn edit(clip: &Clip) -> Edit {
        Edit::new(
            clip.duration,
            FrameStyle {
                background: 0,
                ..FrameStyle::default()
            },
        )
    }

    fn export(settings: Settings) -> Progress {
        let (tx, rx) = std::sync::mpsc::channel();
        let _job = start(settings, move |p| {
            let _ = tx.send(p);
        });
        loop {
            match rx
                .recv_timeout(std::time::Duration::from_secs(120))
                .expect("export timed out")
            {
                Progress::Running { .. } => continue,
                other => return other,
            }
        }
    }

    fn settings(clip: Arc<Clip>, format: Format, dir: &Path) -> Settings {
        Settings {
            edit: edit(&clip),
            clip,
            format,
            scale_percent: 100,
            fps: 30,
            quality: Quality::Small,
            dir: dir.to_owned(),
            tools: Arc::new(tools::detect()),
        }
    }

    fn temp_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!("heartkelp-test-{tag}-{}", std::process::id()))
    }

    #[test]
    fn plan_samples_what_is_on_screen_at_each_tick() {
        let c = clip(10, 16, 16); // frames at 0.0, 0.1, ... 0.9; duration 1.0
        // 10 fps, variable: every frame once, on the grid.
        let p = plan(&c, (0.0, 1.0), 10, false);
        assert_eq!(p.frames.len(), 10);
        assert_eq!(p.frames[0], (0, 0.0));
        assert!((p.frames[9].1 - 0.9).abs() < 1e-9);
        assert!((p.duration - 1.0).abs() < 1e-9);
        // 5 fps: every other frame.
        let p = plan(&c, (0.0, 1.0), 5, false);
        assert_eq!(
            p.frames.iter().map(|f| f.0).collect::<Vec<_>>(),
            vec![0, 2, 4, 6, 8]
        );
        // Constant 30 fps: every tick, frames repeated.
        let p = plan(&c, (0.0, 1.0), 30, true);
        assert_eq!(p.frames.len(), 30);
        assert_eq!(p.frames[2].0, 0);
        assert_eq!(p.frames[3].0, 1);
        // Trimmed: starts on the frame showing at the in-point.
        let p = plan(&c, (0.25, 0.65), 10, false);
        assert_eq!(p.frames[0], (2, 0.0));
        assert!((p.duration - 0.4).abs() < 1e-9);
    }

    #[test]
    fn a_still_recording_is_one_frame_however_long() {
        let mut writer = ClipWriter::create(8, 8).unwrap();
        writer.push(&[7u8; 8 * 8 * 4], 0.0).unwrap();
        let c = writer.finish(5.0).unwrap();
        assert_eq!(plan(&c, (0.0, 5.0), 30, false).frames, vec![(0, 0.0)]);
        assert_eq!(plan(&c, (0.0, 5.0), 30, true).frames.len(), 150);
    }

    #[test]
    fn exports_a_playable_gif() {
        let dir = temp_dir("gif");
        let done = export(settings(clip(8, 48, 32), Format::Gif, &dir));
        let Progress::Done {
            path, bytes, size, ..
        } = done
        else {
            panic!("{done:?}")
        };
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[..6], b"GIF89a");
        assert_eq!(data.len() as u64, bytes);
        assert_eq!(size, (48, 32));
        assert_eq!(u16::from_le_bytes([data[6], data[7]]), 48);
        assert_eq!(u16::from_le_bytes([data[8], data[9]]), 32);
        assert!(!PathBuf::from(format!("{}.part", path.display())).exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exports_an_animated_webp() {
        let dir = temp_dir("webp");
        let done = export(settings(clip(8, 48, 32), Format::Webp, &dir));
        let Progress::Done { path, .. } = done else {
            panic!("{done:?}")
        };
        let data = std::fs::read(&path).unwrap();
        assert_eq!(&data[..4], b"RIFF");
        assert_eq!(&data[8..12], b"WEBP");
        // An animation carries an ANIM chunk.
        assert!(data.windows(4).any(|w| w == b"ANIM"), "not animated");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exports_video_when_an_encoder_is_installed() {
        let tools = tools::detect();
        for (format, magic_at, magic) in [
            (Format::Mp4, 4usize, &b"ftyp"[..]),
            (Format::Webm, 0, &[0x1A, 0x45, 0xDF, 0xA3][..]),
        ] {
            if !tools.available(format) {
                eprintln!("skipping {}: no encoder on this machine", format.label());
                continue;
            }
            let dir = temp_dir(format.extension());
            // Odd source size: video output must come out even.
            let done = export(settings(clip(12, 65, 49), format, &dir));
            let Progress::Done { path, size, .. } = done else {
                panic!("{}: {done:?}", format.label())
            };
            assert_eq!((size.0 % 2, size.1 % 2), (0, 0));
            let data = std::fs::read(&path).unwrap();
            assert_eq!(
                &data[magic_at..magic_at + magic.len()],
                magic,
                "{}",
                format.label()
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    /// ffmpeg wins when both are installed, so drive GStreamer directly.
    #[test]
    fn gstreamer_pipelines_work_when_installed() {
        let gst = PathBuf::from("/usr/bin/gst-launch-1.0");
        let has = |element: &str| {
            std::process::Command::new("/usr/bin/gst-inspect-1.0")
                .args(["--exists", element])
                .status()
                .is_ok_and(|s| s.success())
        };
        for (format, needs, magic_at, magic) in [
            (Format::Mp4, ["x264enc", "mp4mux"], 4usize, &b"ftyp"[..]),
            (
                Format::Webm,
                ["vp9enc", "webmmux"],
                0,
                &[0x1A, 0x45, 0xDF, 0xA3][..],
            ),
        ] {
            if !gst.exists() || !needs.iter().all(|e| has(e)) {
                eprintln!(
                    "skipping GStreamer {}: elements not installed",
                    format.label()
                );
                continue;
            }
            let dir = temp_dir(&format!("gst-{}", format.extension()));
            let encoder = Some(tools::Encoder::Gst(gst.clone()));
            let mut s = settings(clip(12, 64, 48), format, &dir);
            s.tools = Arc::new(Tools {
                h264: encoder.clone(),
                vp9: encoder,
            });
            let done = export(s);
            let Progress::Done { path, bytes, .. } = done else {
                panic!("GStreamer {}: {done:?}", format.label())
            };
            assert!(
                bytes > 200,
                "GStreamer {} wrote {bytes} bytes",
                format.label()
            );
            let data = std::fs::read(&path).unwrap();
            assert_eq!(
                &data[magic_at..magic_at + magic.len()],
                magic,
                "GStreamer {}",
                format.label()
            );
            let _ = std::fs::remove_dir_all(dir);
        }
    }

    #[test]
    fn stopping_an_export_leaves_no_file_behind() {
        let dir = temp_dir("stop");
        // Long enough that it cannot have finished by the time it is stopped.
        let job = start(settings(clip(400, 320, 240), Format::Gif, &dir), |_| {});
        std::thread::sleep(std::time::Duration::from_millis(60));
        job.finish();
        let left: Vec<_> = std::fs::read_dir(&dir)
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "left behind: {left:?}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_missing_encoder_is_a_clear_error() {
        let dir = temp_dir("none");
        let mut s = settings(clip(3, 32, 32), Format::Mp4, &dir);
        s.tools = Arc::new(Tools::default());
        let Progress::Failed(message) = export(s) else {
            panic!("expected a failure")
        };
        assert!(message.contains("ffmpeg"), "{message}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edits_shape_the_output() {
        let c = clip(4, 120, 80);
        let mut e = edit(&c);
        e.crop = Some(PxRect::new(10, 10, 60, 40));
        e.zones.push(Zone {
            rect: PxRect::new(20, 20, 20, 20),
            style: ZoneStyle::Solid,
        });
        assert_eq!(output_size(&c, &e, 100, Format::Gif), (60, 40));
        assert_eq!(output_size(&c, &e, 50, Format::Gif), (30, 20));
        e.frame.background = 1;
        let framed = output_size(&c, &e, 100, Format::Mp4);
        assert!(
            framed.0 > 60
                && framed.1 > 40
                && framed.0.is_multiple_of(2)
                && framed.1.is_multiple_of(2)
        );
    }

    #[test]
    fn byte_formatting() {
        assert_eq!(format_bytes(12), "12 B");
        assert_eq!(format_bytes(340_400), "340 KB");
        assert_eq!(format_bytes(2_440_000), "2.4 MB");
    }
}
