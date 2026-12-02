//! Records for a few seconds and reports what the pipeline delivered.
//!
//!   capture_probe region X Y W H [fps] [seconds] [out.png]
//!   capture_probe screen CONNECTOR W H [fps] [seconds] [out.png]
use std::sync::mpsc;
use std::time::{Duration, Instant};

use heartkelp::capture::{ClipReader, Event, Recorder, Request, Target};

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let num = |i: usize, d: f64| a.get(i).and_then(|s| s.parse::<f64>().ok()).unwrap_or(d);
    let (target, rest) = match a.get(1).map(String::as_str) {
        Some("region") => (
            Target::Region {
                x: num(2, 0.0) as i32,
                y: num(3, 0.0) as i32,
                width: num(4, 640.0) as u32,
                height: num(5, 360.0) as u32,
                stage: [
                    num(2, 0.0) as i32,
                    num(3, 0.0) as i32,
                    num(4, 640.0) as i32,
                    num(5, 360.0) as i32,
                ],
                output_position: (0, 0),
                output_size: (1920, 1080),
            },
            6,
        ),
        Some("screen") => (
            Target::Screen {
                connector: a[2].clone(),
                position: (0, 0),
                size: (num(3, 1920.0) as i32, num(4, 1080.0) as i32),
            },
            5,
        ),
        _ => panic!(
            "usage: capture_probe region X Y W H [fps] [secs] [png] | screen CONNECTOR W H [fps] [secs] [png]"
        ),
    };
    let fps = num(rest, 30.0) as u32;
    let secs = num(rest + 1, 3.0);
    let png = a.get(rest + 2).cloned();

    let (tx, rx) = mpsc::channel();
    let t0 = Instant::now();
    let mut rec = Recorder::start(
        Request {
            target,
            fps,
            show_cursor: true,
            restore_token: None,
        },
        tx,
        || {},
    );
    let mut ready_at = None;
    let clip = loop {
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(Event::Ready {
                width,
                height,
                provider,
            }) => {
                println!(
                    "ready after {:.0} ms via {provider}: {width}x{height}",
                    t0.elapsed().as_secs_f64() * 1e3
                );
                rec.begin();
                ready_at = Some(Instant::now());
            }
            Ok(Event::Finished(clip)) => break clip,
            Ok(Event::Failed(e)) => panic!("failed: {e}"),
            Ok(other) => println!("event: {other:?}"),
            Err(_) => {}
        }
        if ready_at.is_some_and(|t| t.elapsed().as_secs_f64() >= secs) {
            ready_at = None;
            let t = Instant::now();
            rec.stop();
            println!("stop requested (clock {:.3}s)", rec.clock.elapsed());
            let _ = t;
        }
    };
    println!("{clip:?}");
    let n = clip.frames.len();
    let raw = clip.frame_bytes() as f64 * n as f64;
    println!(
        "frames={n} duration={:.3}s avg_fps={:.2} dropped={} ratio={:.1}x ({:.1} MB raw -> {:.2} MB)",
        clip.duration,
        n as f64 / clip.duration,
        rec.stats.dropped.load(std::sync::atomic::Ordering::Relaxed),
        raw / clip.bytes.max(1) as f64,
        raw / 1e6,
        clip.bytes as f64 / 1e6
    );
    if n > 2 {
        let mut d: Vec<f64> = clip
            .frames
            .windows(2)
            .map(|w| (w[1].pts - w[0].pts) * 1e3)
            .collect();
        d.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "dt ms: min {:.1}  p10 {:.1}  median {:.1}  p90 {:.1}  max {:.1}   first pts {:.3}  last pts {:.3}",
            d[0],
            d[d.len() / 10],
            d[d.len() / 2],
            d[d.len() * 9 / 10],
            d[d.len() - 1],
            clip.frames[0].pts,
            clip.frames[n - 1].pts
        );
    }
    let mut reader = ClipReader::new(clip.clone());
    let t = Instant::now();
    for i in 0..n {
        reader.get(i).unwrap();
    }
    println!(
        "sequential decode: {:.2} ms/frame",
        t.elapsed().as_secs_f64() * 1e3 / n.max(1) as f64
    );
    // Optional export timing: HK_EXPORT="gif:balanced:100,mp4:high:100,webp:small:50"
    // (format:quality:scale%), each run in turn on the clip just recorded.
    // HK_BACKGROUND=N frames it on catalog entry N; HK_EXPORT_FPS sets the
    // export frame rate (default: the capture rate); HK_EXPORT_CROP and
    // HK_EXPORT_TRIM cut the picture and the time range; HK_EXPORT_DIR
    // keeps the files.
    if let Ok(spec) = std::env::var("HK_EXPORT") {
        use heartkelp::config::Quality;
        use heartkelp::edit::{Edit, FrameStyle};
        use heartkelp::export::{self, Format, Progress};
        // HK_EXPORT_DIR keeps the files; otherwise they are timed and deleted.
        let keep = std::env::var_os("HK_EXPORT_DIR").map(std::path::PathBuf::from);
        let dir = keep.clone().unwrap_or_else(|| {
            std::env::temp_dir().join(format!("heartkelp-export-bench-{}", std::process::id()))
        });
        let tools = std::sync::Arc::new(export::tools::detect());
        let background: u8 = std::env::var("HK_BACKGROUND")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        for item in spec.split(',') {
            let mut parts = item.split(':');
            let format = match parts.next().unwrap_or("gif") {
                "mp4" => Format::Mp4,
                "webm" => Format::Webm,
                "webp" => Format::Webp,
                _ => Format::Gif,
            };
            let q = parts.next().unwrap_or("balanced");
            let quality = match q {
                "high" => Quality::High,
                "small" => Quality::Small,
                _ => Quality::Balanced,
            };
            let scale: u32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(100);
            let mut edit = Edit::new(
                clip.duration,
                FrameStyle {
                    background,
                    ..FrameStyle::default()
                },
            );
            // HK_EXPORT_CROP="x,y,w,h": keep only that part of the picture.
            if let Ok(spec) = std::env::var("HK_EXPORT_CROP") {
                let n: Vec<u32> = spec
                    .split(',')
                    .filter_map(|v| v.trim().parse().ok())
                    .collect();
                if let [x, y, w, h] = n[..] {
                    edit.crop = Some(heartkelp::edit::PxRect::new(x, y, w, h));
                }
            }
            // HK_EXPORT_TRIM="1.5,20": keep only that range, in seconds.
            if let Ok(range) = std::env::var("HK_EXPORT_TRIM")
                && let Some((a, b)) = range.split_once(',')
                && let (Ok(a), Ok(b)) = (a.trim().parse::<f64>(), b.trim().parse::<f64>())
            {
                let a = a.clamp(0.0, clip.duration);
                edit.trim = (a, b.clamp(a, clip.duration));
            }
            let (tx, rx) = mpsc::channel();
            let started = Instant::now();
            let _job = export::start(
                export::Settings {
                    clip: clip.clone(),
                    edit,
                    format,
                    scale_percent: scale,
                    fps: std::env::var("HK_EXPORT_FPS")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(fps),
                    quality,
                    dir: dir.clone(),
                    tools: tools.clone(),
                },
                move |p| {
                    let _ = tx.send(p);
                },
            );
            loop {
                match rx.recv().unwrap() {
                    Progress::Running { .. } => {}
                    Progress::Done {
                        bytes,
                        size,
                        frames,
                        ..
                    } => {
                        let secs = started.elapsed().as_secs_f64();
                        println!(
                            "export {:>4} {q:>8} @ {scale:>3}% ({}x{}, {frames} frames): {secs:6.2} s  {:6.1} frames/s  {:6.2} MB  ({:.1}x the clip's length)",
                            format.label(),
                            size.0,
                            size.1,
                            frames as f64 / secs,
                            bytes as f64 / 1e6,
                            secs / clip.duration
                        );
                        break;
                    }
                    other => {
                        println!("export {} {q} @ {scale}%: {other:?}", format.label());
                        break;
                    }
                }
            }
        }
        if keep.is_none() {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    if let Some(path) = png {
        let frame = reader.get(n - 1).unwrap();
        let mut rgba = Vec::with_capacity(frame.len());
        for p in frame.chunks_exact(4) {
            rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        let file = std::io::BufWriter::new(std::fs::File::create(&path).unwrap());
        let mut enc = png::Encoder::new(file, clip.width, clip.height);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        println!("last frame -> {path}");
    }
}
