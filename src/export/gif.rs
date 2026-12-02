//! GIF via gifski.

use std::fs::File;
use std::path::Path;
use std::sync::Arc;
use std::thread::JoinHandle;

use gifski::progress::ProgressReporter;
use imgref::ImgVec;
use rgb::RGBA8;

use super::{Plan, Reporter, Sink};
use crate::config::Quality;

pub(super) struct GifSink {
    /// Dropped to tell gifski the stream has ended. The writer thread runs
    /// until that happens, so this must go away on every exit path — which
    /// owning it here guarantees.
    collector: Option<gifski::Collector>,
    writer: Option<JoinHandle<Result<(), String>>>,
    width: usize,
    height: usize,
    /// gifski's rule for how long the last frame stays up: offset every
    /// timestamp by that duration (see `Collector::add_frame_rgba`).
    hold: f64,
    index: usize,
}

struct Bridge(Arc<Reporter>);

impl ProgressReporter for Bridge {
    fn increase(&mut self) -> bool {
        // gifski calls this as each frame is *written*, which is the
        // honest measure of progress: frames queue up long before that.
        self.0.frame_done();
        !self.0.cancelled()
    }

    fn written_bytes(&mut self, bytes: u64) {
        self.0.set_bytes(bytes);
    }

    fn done(&mut self, _msg: &str) {}
}

impl GifSink {
    pub(super) fn new(
        path: &Path,
        width: u32,
        height: u32,
        quality: Quality,
        plan: &Plan,
        reporter: Arc<Reporter>,
    ) -> Result<GifSink, String> {
        let (q, fast) = quality.gifski();
        let (collector, writer) = gifski::new(gifski::Settings {
            width: Some(width),
            height: Some(height),
            quality: q,
            fast,
            repeat: gifski::Repeat::Infinite,
        })
        .map_err(|e| format!("GIF encoder: {e}"))?;
        let file =
            File::create(path).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        let writer = std::thread::Builder::new()
            .name("gif-writer".into())
            .spawn(move || {
                writer
                    .write(file, &mut Bridge(reporter))
                    .map_err(|e| format!("GIF encoder: {e}"))
            })
            .map_err(|e| format!("Cannot start the GIF writer: {e}"))?;
        let last = plan.frames.last().map_or(0.0, |f| f.1);
        Ok(GifSink {
            collector: Some(collector),
            writer: Some(writer),
            width: width as usize,
            height: height as usize,
            hold: (plan.duration - last).max(0.02),
            index: 0,
        })
    }
}

impl Sink for GifSink {
    fn push(&mut self, bgrx: &[u8], t: f64) -> Result<(), String> {
        let pixels: Vec<RGBA8> = bgrx
            .chunks_exact(4)
            .map(|p| RGBA8::new(p[2], p[1], p[0], 255))
            .collect();
        let collector = self
            .collector
            .as_ref()
            .ok_or("GIF encoder already closed")?;
        collector
            .add_frame_rgba(
                self.index,
                ImgVec::new(pixels, self.width, self.height),
                self.hold + t,
            )
            .map_err(|e| format!("GIF encoder: {e}"))?;
        self.index += 1;
        Ok(())
    }

    fn finish(mut self: Box<Self>, _end: f64) -> Result<(), String> {
        self.collector = None;
        match self.writer.take() {
            Some(writer) => writer
                .join()
                .unwrap_or_else(|_| Err("The GIF writer panicked".into())),
            None => Ok(()),
        }
    }
}

impl Drop for GifSink {
    fn drop(&mut self) {
        // On an early exit, end the stream and wait so the file handle is
        // closed before the caller deletes the partial file.
        self.collector = None;
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}
