//! MP4 (H.264) and WebM (VP9) through an external encoder.
//!
//! Composed frames are piped as raw BGRx into `ffmpeg` or `gst-launch-1.0`
//! at a constant frame rate. The child writes the container itself.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};

use super::tools::{Encoder, Tools};
use super::{Format, Reporter, Sink};
use crate::config::Quality;

pub(super) struct VideoSink {
    child: Option<Child>,
    stdin: Option<ChildStdin>,
    /// The tail of the encoder's stderr, for error messages.
    log: Arc<Mutex<String>>,
    program: &'static str,
    path: PathBuf,
    frame_bytes: usize,
    pushed: usize,
    reporter: Arc<Reporter>,
}

impl VideoSink {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        tools: &Tools,
        format: Format,
        path: &Path,
        width: u32,
        height: u32,
        fps: u32,
        quality: Quality,
        reporter: Arc<Reporter>,
    ) -> Result<VideoSink, String> {
        let encoder = tools.for_format(format).ok_or_else(|| {
            format!(
                "No {} encoder found. Install ffmpeg to export {}.",
                codec(format),
                format.label()
            )
        })?;
        let (mut command, program) = match encoder {
            Encoder::Ffmpeg(bin) => (
                ffmpeg(bin, format, path, width, height, fps, quality),
                "ffmpeg",
            ),
            Encoder::Gst(bin) => (
                gstreamer(bin, format, path, width, height, fps, quality),
                "GStreamer",
            ),
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("Cannot start {program}: {e}"))?;
        let stdin = child.stdin.take();
        let log = Arc::new(Mutex::new(String::new()));
        if let Some(mut stderr) = child.stderr.take() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut chunk = [0u8; 1024];
                while let Ok(n) = stderr.read(&mut chunk) {
                    if n == 0 {
                        break;
                    }
                    let mut log = log.lock().unwrap();
                    log.push_str(&String::from_utf8_lossy(&chunk[..n]));
                    // Only the end matters, and it must not grow forever.
                    if log.len() > 4096 {
                        let cut = log.len() - 2048;
                        let cut = (cut..log.len())
                            .find(|i| log.is_char_boundary(*i))
                            .unwrap_or(0);
                        log.drain(..cut);
                    }
                }
            });
        }
        Ok(VideoSink {
            child: Some(child),
            stdin,
            log,
            program,
            path: path.to_owned(),
            frame_bytes: width as usize * height as usize * 4,
            pushed: 0,
            reporter,
        })
    }

    /// The encoder's last complaint, as a one-line error.
    fn failure(&self) -> String {
        let log = self.log.lock().unwrap();
        match log.lines().rev().map(str::trim).find(|l| !l.is_empty()) {
            Some(line) => format!("{}: {line}", self.program),
            None => format!("{} stopped unexpectedly", self.program),
        }
    }
}

fn codec(format: Format) -> &'static str {
    if format == Format::Mp4 {
        "H.264"
    } else {
        "VP9"
    }
}

fn ffmpeg(
    bin: &Path,
    format: Format,
    out: &Path,
    w: u32,
    h: u32,
    fps: u32,
    quality: Quality,
) -> Command {
    let mut c = Command::new(bin);
    c.args(["-hide_banner", "-loglevel", "error", "-y"]);
    c.args([
        "-f",
        "rawvideo",
        "-pix_fmt",
        "bgr0",
        "-s",
        &format!("{w}x{h}"),
        "-r",
        &fps.to_string(),
        "-i",
        "pipe:0",
    ]);
    c.arg("-an");
    match format {
        Format::Mp4 => {
            // CRF: lower is better. 4:2:0 and +faststart are what browsers
            // and chat apps expect of an MP4.
            let crf = match quality {
                Quality::High => "16",
                Quality::Balanced => "21",
                Quality::Small => "27",
            };
            c.args([
                "-c:v", "libx264", "-preset", "medium", "-crf", crf, "-pix_fmt", "yuv420p",
            ]);
            c.args(["-movflags", "+faststart", "-f", "mp4"]);
        }
        _ => {
            let crf = match quality {
                Quality::High => "24",
                Quality::Balanced => "32",
                Quality::Small => "40",
            };
            c.args([
                "-c:v",
                "libvpx-vp9",
                "-crf",
                crf,
                "-b:v",
                "0",
                "-deadline",
                "good",
                "-cpu-used",
                "4",
            ]);
            c.args(["-row-mt", "1", "-pix_fmt", "yuv420p", "-f", "webm"]);
        }
    }
    c.arg(out);
    c
}

fn gstreamer(
    bin: &Path,
    format: Format,
    out: &Path,
    w: u32,
    h: u32,
    fps: u32,
    quality: Quality,
) -> Command {
    let mut c = Command::new(bin);
    c.args(["-q", "fdsrc", "fd=0", "!", "rawvideoparse", "format=bgrx"]);
    c.args([
        &format!("width={w}"),
        &format!("height={h}"),
        &format!("framerate={fps}/1"),
    ]);
    c.args(["!", "videoconvert", "!", "video/x-raw,format=I420", "!"]);
    match format {
        Format::Mp4 => {
            let q = match quality {
                Quality::High => "18",
                Quality::Balanced => "23",
                Quality::Small => "28",
            };
            // x264enc negotiates the AVC stream format mp4mux wants by
            // itself; going through h264parse would need plugins-bad.
            c.args([
                "x264enc",
                "pass=quant",
                &format!("quantizer={q}"),
                "speed-preset=medium",
                "!",
            ]);
            c.args(["mp4mux", "faststart=true", "!"]);
        }
        _ => {
            let q = match quality {
                Quality::High => "24",
                Quality::Balanced => "32",
                Quality::Small => "40",
            };
            c.args([
                "vp9enc",
                "end-usage=cq",
                &format!("cq-level={q}"),
                "target-bitrate=0",
            ]);
            c.args([
                "deadline=1",
                "cpu-used=4",
                "row-mt=true",
                "!",
                "webmmux",
                "!",
            ]);
        }
    }
    c.args(["filesink", &format!("location={}", out.display())]);
    c
}

impl Sink for VideoSink {
    fn push(&mut self, bgrx: &[u8], _t: f64) -> Result<(), String> {
        let frame = bgrx
            .get(..self.frame_bytes)
            .ok_or("Video encoder: short frame")?;
        let stdin = self.stdin.as_mut().ok_or("Video encoder already closed")?;
        // A write error means the encoder exited; its stderr says why.
        if stdin.write_all(frame).is_err() {
            return Err(self.failure());
        }
        self.pushed += 1;
        if self.pushed.is_multiple_of(8)
            && let Ok(meta) = std::fs::metadata(&self.path)
        {
            self.reporter.set_bytes(meta.len());
        }
        self.reporter.frame_done();
        Ok(())
    }

    fn finish(mut self: Box<Self>, _end: f64) -> Result<(), String> {
        // Closing the pipe is the end-of-stream signal.
        self.stdin = None;
        let status = match self.child.take() {
            Some(mut child) => child.wait().map_err(|e| format!("{}: {e}", self.program))?,
            None => return Ok(()),
        };
        if status.success() {
            Ok(())
        } else {
            Err(self.failure())
        }
    }
}

impl Drop for VideoSink {
    fn drop(&mut self) {
        self.stdin = None;
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}
