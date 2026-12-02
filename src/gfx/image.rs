//! Downscaling of captured frames for previews, thumbnails and scaled
//! exports.
//!
//! Frames are BGRx. Screen content is full of one-pixel text strokes, so a
//! point or bilinear sample would shimmer; every output pixel here is a
//! proper weighted average of all the source pixels under it. The work is
//! done by `fast_image_resize`, which picks SSE4.1, AVX2 or NEON at run
//! time. Two filters are used:
//!
//! - whole-number ratios (a 4K clip at half size) use a box: each output
//!   pixel is the plain mean of its block, the sharpest result there is;
//! - everything else uses a Hamming window, which stays crisp without the
//!   uneven stroke weights a box gives at fractional ratios.

use fast_image_resize::images::{CroppedImage, CroppedImageMut, Image, ImageRef};
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};

/// Reusable scratch space so steady-state playback allocates nothing.
#[derive(Default)]
pub struct Scaler {
    resizer: Resizer,
}

impl Scaler {
    pub fn new() -> Scaler {
        Scaler::default()
    }

    /// Scale `src` (`sw` x `sh`, 4 bytes per pixel) down to `dw` x `dh` into
    /// `dst`. Output alpha is always opaque. Sizes larger than the source
    /// are clamped to it; callers centre small images rather than blow
    /// them up.
    pub fn downscale(&mut self, src: &[u8], sw: u32, sh: u32, dst: &mut Vec<u8>, dw: u32, dh: u32) {
        self.downscale_part(src, sw, sh, (0, 0, sw, sh), dst, dw, dh);
    }

    /// [`downscale`](Self::downscale) from the `part` (x, y, width, height)
    /// of the source, without copying it out first.
    #[allow(clippy::too_many_arguments)]
    pub fn downscale_part(
        &mut self,
        src: &[u8],
        sw: u32,
        sh: u32,
        part: (u32, u32, u32, u32),
        dst: &mut Vec<u8>,
        dw: u32,
        dh: u32,
    ) {
        let (dw, dh) = (dw.clamp(1, part.2.max(1)), dh.clamp(1, part.3.max(1)));
        dst.resize(dw as usize * dh as usize * 4, 255);
        if !self.downscale_into(src, sw, sh, part, dst, dw, dh, (0, 0, dw, dh)) {
            dst.fill(0);
        }
    }

    /// Scale `part` of the source straight into the rectangle `at`
    /// (x, y, width, height) of a `dst_w` x `dst_h` picture, leaving the
    /// rest of it alone. `at` must be no larger than `part`. Returns
    /// `false`, having written nothing, if either rectangle does not fit
    /// its picture.
    #[allow(clippy::too_many_arguments)]
    pub fn downscale_into(
        &mut self,
        src: &[u8],
        sw: u32,
        sh: u32,
        part: (u32, u32, u32, u32),
        dst: &mut [u8],
        dst_w: u32,
        dst_h: u32,
        at: (u32, u32, u32, u32),
    ) -> bool {
        let (px, py, pw, ph) = part;
        let (ax, ay, aw, ah) = at;
        let fits =
            |x: u32, w: u32, limit: u32| w > 0 && x.checked_add(w).is_some_and(|end| end <= limit);
        if !fits(px, pw, sw) || !fits(py, ph, sh) || !fits(ax, aw, dst_w) || !fits(ay, ah, dst_h) {
            return false;
        }
        if aw > pw || ah > ph {
            return false;
        }
        if src.len() < sw as usize * sh as usize * 4
            || dst.len() < dst_w as usize * dst_h as usize * 4
        {
            return false;
        }
        let (stride, n) = (dst_w as usize * 4, aw as usize * 4);
        let row_at = |y: usize| (ay as usize + y) * stride + ax as usize * 4;
        if (aw, ah) == (pw, ph) {
            // Same size: a row-by-row copy.
            for y in 0..ah as usize {
                let from = ((py as usize + y) * sw as usize + px as usize) * 4;
                dst[row_at(y)..row_at(y) + n].copy_from_slice(&src[from..from + n]);
            }
        } else {
            let whole = pw % aw == 0 && ph % ah == 0 && pw / aw == ph / ah;
            let filter = if whole {
                FilterType::Box
            } else {
                FilterType::Hamming
            };
            let options = ResizeOptions::new()
                .resize_alg(ResizeAlg::Convolution(filter))
                // The fourth byte is padding, not alpha to weight by.
                .use_alpha(false);
            let done = ImageRef::new(sw, sh, src, PixelType::U8x4)
                .ok()
                .and_then(|source| {
                    // A view of just the part, so the filter cannot reach past
                    // its edge: what was cropped away must not tint the rim.
                    let part = CroppedImage::new(&source, px, py, pw, ph).ok()?;
                    let mut picture =
                        Image::from_slice_u8(dst_w, dst_h, dst, PixelType::U8x4).ok()?;
                    let mut target = CroppedImageMut::new(&mut picture, ax, ay, aw, ah).ok()?;
                    self.resizer.resize(&part, &mut target, &options).ok()
                });
            if done.is_none() {
                return false;
            }
        }
        for y in 0..ah as usize {
            for px in dst[row_at(y)..row_at(y) + n].chunks_exact_mut(4) {
                px[3] = 255;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: u32, h: u32, bgr: [u8; 3]) -> Vec<u8> {
        let mut v = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..w * h {
            v.extend_from_slice(&[bgr[0], bgr[1], bgr[2], 0]);
        }
        v
    }

    #[test]
    fn flat_colour_survives_every_ratio() {
        let mut s = Scaler::new();
        let mut out = Vec::new();
        for (sw, sh, dw, dh) in [
            (64, 64, 64, 64),
            (64, 64, 32, 32),
            (640, 360, 427, 240),
            (1920, 1080, 640, 360),
            (3840, 2160, 500, 281),
            (100, 37, 99, 36),
            (7, 5, 3, 2),
        ] {
            let src = solid(sw, sh, [10, 128, 250]);
            s.downscale(&src, sw, sh, &mut out, dw, dh);
            assert_eq!(out.len(), (dw * dh * 4) as usize);
            for px in out.chunks_exact(4) {
                assert_eq!(px, &[10, 128, 250, 255], "{sw}x{sh} -> {dw}x{dh}");
            }
        }
    }

    #[test]
    fn averages_a_checkerboard() {
        // 2x2 blocks of black/white average to mid grey at half size.
        let (w, h) = (8u32, 8u32);
        let mut src = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let v = if (x + y) % 2 == 0 { 255 } else { 0 };
                src.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let mut out = Vec::new();
        Scaler::new().downscale(&src, w, h, &mut out, 4, 4);
        for px in out.chunks_exact(4) {
            assert!((px[0] as i32 - 128).abs() <= 1, "{px:?}");
        }
    }

    #[test]
    fn a_part_of_the_source_can_be_scaled_directly() {
        // Left half red, right half blue; scale only the right half.
        let (w, h) = (40u32, 20u32);
        let mut src = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                src.extend_from_slice(if x < 20 {
                    &[0, 0, 255, 0]
                } else {
                    &[255, 0, 0, 0]
                });
            }
        }
        let mut s = Scaler::new();
        let mut out = Vec::new();
        for (dw, dh) in [(20, 20), (10, 10), (13, 13)] {
            s.downscale_part(&src, w, h, (20, 0, 20, 20), &mut out, dw, dh);
            assert_eq!(out.len(), (dw * dh * 4) as usize);
            assert!(
                out.chunks_exact(4).all(|p| p == [255, 0, 0, 255]),
                "{dw}x{dh}"
            );
        }
        // A part that does not fit the source is refused, not read.
        s.downscale_part(&src, w, h, (30, 0, 20, 20), &mut out, 10, 10);
        assert!(out.chunks_exact(4).all(|p| p[..3] == [0, 0, 0]));
    }

    #[test]
    fn scaling_into_a_picture_touches_only_its_rectangle() {
        let src = solid(64, 64, [10, 20, 30]);
        let mut s = Scaler::new();
        for (aw, ah) in [(32, 32), (64, 60), (21, 17)] {
            let mut dst = vec![7u8; 100 * 80 * 4];
            assert!(
                s.downscale_into(
                    &src,
                    64,
                    64,
                    (0, 0, 64, 64),
                    &mut dst,
                    100,
                    80,
                    (30, 20, aw, ah)
                ),
                "{aw}x{ah}"
            );
            for y in 0..80u32 {
                for x in 0..100u32 {
                    let px = &dst[((y * 100 + x) * 4) as usize..][..4];
                    let inside = (30..30 + aw).contains(&x) && (20..20 + ah).contains(&y);
                    let want: &[u8] = if inside {
                        &[10, 20, 30, 255]
                    } else {
                        &[7, 7, 7, 7]
                    };
                    assert_eq!(px, want, "{aw}x{ah} at {x},{y}");
                }
            }
        }
        // Rectangles that do not fit are refused before anything is written.
        let mut dst = vec![7u8; 100 * 80 * 4];
        assert!(!s.downscale_into(
            &src,
            64,
            64,
            (0, 0, 64, 64),
            &mut dst,
            100,
            80,
            (90, 20, 32, 32)
        ));
        assert!(!s.downscale_into(
            &src,
            64,
            64,
            (40, 0, 64, 64),
            &mut dst,
            100,
            80,
            (0, 0, 32, 32)
        ));
        assert!(!s.downscale_into(
            &src,
            64,
            64,
            (0, 0, 16, 16),
            &mut dst,
            100,
            80,
            (0, 0, 32, 32)
        ));
        assert!(dst.iter().all(|b| *b == 7));
    }

    #[test]
    fn detail_is_averaged_not_sampled() {
        // One-pixel stripes at a fractional ratio: a point sampler would
        // give pure black and white; an average gives greys throughout.
        let (w, h) = (300u32, 8u32);
        let mut src = Vec::new();
        for _y in 0..h {
            for x in 0..w {
                let v = if x % 2 == 0 { 255 } else { 0 };
                src.extend_from_slice(&[v, v, v, 255]);
            }
        }
        let mut out = Vec::new();
        Scaler::new().downscale(&src, w, h, &mut out, 137, 4);
        let extremes = out
            .chunks_exact(4)
            .filter(|p| p[0] < 16 || p[0] > 239)
            .count();
        assert_eq!(extremes, 0, "some pixels were point-sampled");
    }

    #[test]
    fn never_upscales() {
        let src = solid(10, 10, [1, 2, 3]);
        let mut out = Vec::new();
        Scaler::new().downscale(&src, 10, 10, &mut out, 40, 40);
        assert_eq!(out.len(), 10 * 10 * 4);
    }
}
