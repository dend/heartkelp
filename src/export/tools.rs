//! Finding a video encoder on this machine.
//!
//! H.264 and VP9 encoders are not bundled: they are large, and H.264 is
//! patent-encumbered, so like other free desktop recorders Heartkelp uses
//! the ones the system already has. Two front ends are understood:
//! `ffmpeg` and GStreamer's `gst-launch-1.0`. A machine can have several
//! ffmpeg builds with different encoders compiled in, so every candidate
//! is asked what it supports and each format picks the first that works.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::Format;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Encoder {
    Ffmpeg(PathBuf),
    Gst(PathBuf),
}

/// What was found. `None` for a codec means that format is unavailable.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Tools {
    pub h264: Option<Encoder>,
    pub vp9: Option<Encoder>,
}

impl Tools {
    pub fn for_format(&self, format: Format) -> Option<&Encoder> {
        match format {
            Format::Mp4 => self.h264.as_ref(),
            Format::Webm => self.vp9.as_ref(),
            Format::Gif | Format::Webp => None,
        }
    }

    /// GIF and WebP are built in; video needs an installed encoder.
    pub fn available(&self, format: Format) -> bool {
        !format.is_video() || self.for_format(format).is_some()
    }
}

/// Probe the system. Runs a few short subprocesses (tens of milliseconds);
/// call it off the UI thread.
pub fn detect() -> Tools {
    let mut tools = Tools::default();
    for ffmpeg in candidates("ffmpeg") {
        let Some(encoders) = run(Command::new(&ffmpeg).args(["-hide_banner", "-encoders"])) else {
            continue;
        };
        let has = |name: &str| {
            encoders
                .lines()
                .any(|l| l.split_whitespace().nth(1) == Some(name))
        };
        if tools.h264.is_none() && has("libx264") {
            tools.h264 = Some(Encoder::Ffmpeg(ffmpeg.clone()));
        }
        if tools.vp9.is_none() && has("libvpx-vp9") {
            tools.vp9 = Some(Encoder::Ffmpeg(ffmpeg.clone()));
        }
        if tools.h264.is_some() && tools.vp9.is_some() {
            return tools;
        }
    }
    // Whatever ffmpeg could not cover, try GStreamer.
    if let Some(gst) = candidates("gst-launch-1.0").into_iter().next() {
        let inspect = gst.with_file_name("gst-inspect-1.0");
        let has = |elements: &[&str]| {
            elements.iter().all(|e| {
                Command::new(&inspect)
                    .args(["--exists", e])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success())
            })
        };
        if tools.h264.is_none() && has(&["rawvideoparse", "x264enc", "mp4mux"]) {
            tools.h264 = Some(Encoder::Gst(gst.clone()));
        }
        if tools.vp9.is_none() && has(&["rawvideoparse", "vp9enc", "webmmux"]) {
            tools.vp9 = Some(Encoder::Gst(gst));
        }
    }
    tools
}

/// Every distinct executable called `name` on `PATH` and in the usual
/// places a desktop-launched app's `PATH` may be missing.
fn candidates(name: &str) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".local/bin"));
    }
    dirs.extend(["/usr/local/bin", "/usr/bin", "/bin", "/snap/bin"].map(PathBuf::from));
    let mut found: Vec<PathBuf> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let path = dir.join(name);
        if !is_executable(&path) {
            continue;
        }
        // The same binary is often reachable through several directories.
        let real = path.canonicalize().unwrap_or_else(|_| path.clone());
        if !seen.contains(&real) {
            seen.push(real);
            found.push(path);
        }
    }
    found
}

fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// Run a short command and return its stdout, giving up after a few
/// seconds so a broken wrapper script cannot hang the app.
fn run(command: &mut Command) -> Option<String> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut stdout, &mut text);
        text
    });
    let deadline = Instant::now() + Duration::from_secs(4);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    reader.join().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_formats_never_need_tools() {
        let none = Tools::default();
        assert!(none.available(Format::Gif));
        assert!(none.available(Format::Webp));
        assert!(!none.available(Format::Mp4));
        assert!(!none.available(Format::Webm));
    }

    #[test]
    fn detection_terminates_and_is_self_consistent() {
        let tools = detect();
        for format in Format::ALL {
            assert_eq!(
                tools.available(format),
                !format.is_video() || tools.for_format(format).is_some()
            );
        }
    }

    #[test]
    fn a_hung_command_is_abandoned() {
        let started = Instant::now();
        assert!(run(Command::new("sleep").arg("30")).is_none());
        assert!(started.elapsed() < Duration::from_secs(8));
    }
}
