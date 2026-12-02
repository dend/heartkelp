//! Animated WebP via libwebp's animation encoder.
//!
//! libwebp is compiled in (the `libwebp-sys` crate bundles its source), so
//! this format needs nothing installed. Frames go straight in as BGRx.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use libwebp_sys as webp;

use super::{Reporter, Sink};
use crate::config::Quality;

pub(super) struct WebpSink {
    encoder: *mut webp::WebPAnimEncoder,
    config: webp::WebPConfig,
    path: PathBuf,
    width: i32,
    height: i32,
    /// Timestamp of the previous frame, ms. libwebp needs them increasing.
    last_ms: i32,
    reporter: Arc<Reporter>,
}

impl WebpSink {
    pub(super) fn new(
        path: &Path,
        width: u32,
        height: u32,
        quality: Quality,
        reporter: Arc<Reporter>,
    ) -> Result<WebpSink, String> {
        // libwebp's hard limit per dimension.
        if width > 16383 || height > 16383 {
            return Err("WebP cannot hold a picture this large".into());
        }
        let q = match quality {
            Quality::High => 92.0,
            Quality::Balanced => 80.0,
            Quality::Small => 60.0,
        };
        let mut config =
            webp::WebPConfig::new_with_preset(webp::WebPPreset::WEBP_PRESET_DEFAULT, q)
                .map_err(|_| "WebP encoder: bad configuration")?;
        // Method 4 is libwebp's own speed/size midpoint; threads help on
        // large frames.
        config.method = 4;
        config.thread_level = 1;

        // SAFETY: plain C structs initialised by libwebp's own init calls,
        // checked for failure before use.
        let encoder = unsafe {
            let mut options = std::mem::MaybeUninit::<webp::WebPAnimEncoderOptions>::uninit();
            if webp::WebPAnimEncoderOptionsInitInternal(
                options.as_mut_ptr(),
                webp::WebPGetMuxABIVersion(),
            ) == 0
            {
                return Err("WebP encoder: version mismatch".into());
            }
            let mut options = options.assume_init();
            options.anim_params.loop_count = 0; // forever
            // Let each frame be lossy or lossless, whichever is smaller:
            // flat UI regions often win as lossless.
            options.allow_mixed = 1;
            webp::WebPAnimEncoderNewInternal(
                width as i32,
                height as i32,
                &options,
                webp::WebPGetMuxABIVersion(),
            )
        };
        if encoder.is_null() {
            return Err("WebP encoder: could not start".into());
        }
        Ok(WebpSink {
            encoder,
            config,
            path: path.to_owned(),
            width: width as i32,
            height: height as i32,
            last_ms: -1,
            reporter,
        })
    }

    fn error(&self) -> String {
        // SAFETY: the encoder is live; the returned string is owned by it.
        let detail = unsafe {
            let p = webp::WebPAnimEncoderGetError(self.encoder);
            if p.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
            }
        };
        if detail.is_empty() {
            "WebP encoder failed".into()
        } else {
            format!("WebP encoder: {detail}")
        }
    }
}

impl Sink for WebpSink {
    fn push(&mut self, bgrx: &[u8], t: f64) -> Result<(), String> {
        let expected = self.width as usize * self.height as usize * 4;
        if bgrx.len() < expected {
            return Err("WebP encoder: short frame".into());
        }
        let ms = ((t * 1000.0).round() as i32).max(self.last_ms + 1);
        self.last_ms = ms;
        // SAFETY: `picture` is initialised by libwebp, sized before the
        // import, and freed on every path. The import copies the pixels,
        // so `bgrx` only needs to outlive the call.
        unsafe {
            let mut picture =
                webp::WebPPicture::new().map_err(|_| "WebP encoder: version mismatch")?;
            picture.use_argb = 1;
            picture.width = self.width;
            picture.height = self.height;
            let ok = webp::WebPPictureImportBGRX(&mut picture, bgrx.as_ptr(), self.width * 4) != 0
                && webp::WebPAnimEncoderAdd(self.encoder, &mut picture, ms, &self.config) != 0;
            webp::WebPPictureFree(&mut picture);
            if !ok {
                return Err(self.error());
            }
        }
        self.reporter.frame_done();
        Ok(())
    }

    fn finish(self: Box<Self>, end: f64) -> Result<(), String> {
        let end_ms = ((end * 1000.0).round() as i32).max(self.last_ms + 20);
        // SAFETY: a null frame marks the end of the animation and gives the
        // last frame its duration; `data` is released with libwebp's own
        // call after it has been written out.
        unsafe {
            if webp::WebPAnimEncoderAdd(
                self.encoder,
                std::ptr::null_mut(),
                end_ms,
                std::ptr::null(),
            ) == 0
            {
                return Err(self.error());
            }
            let mut data = webp::WebPData::default();
            if webp::WebPAnimEncoderAssemble(self.encoder, &mut data) == 0 {
                return Err(self.error());
            }
            let bytes = std::slice::from_raw_parts(data.bytes, data.size);
            let written = std::fs::write(&self.path, bytes);
            self.reporter.set_bytes(data.size as u64);
            webp::WebPDataClear(&mut data);
            written.map_err(|e| format!("Cannot write {}: {e}", self.path.display()))
        }
    }
}

impl Drop for WebpSink {
    fn drop(&mut self) {
        // SAFETY: created by `WebPAnimEncoderNewInternal`, deleted once.
        unsafe { webp::WebPAnimEncoderDelete(self.encoder) };
    }
}
