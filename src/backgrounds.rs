//! Backgrounds the recording can be framed on.
//!
//! Two kinds:
//!
//! - **Rendered scenes**: 3D pictures made in Blender
//!   (`tools/blender/backgrounds.py` builds every one of them from code)
//!   and bundled as WebP. They are scaled to cover the canvas.
//! - **Mesh gradients**, generated on demand: a handful of colour anchors
//!   blended smoothly across the canvas. They cost nothing to ship, are
//!   resolution independent, and are dithered so they never band.
//!
//! Background ids are 1-based indexes into [`CATALOG`]; id 0 means "no
//! background" and is handled by the compositor. Settings store the name,
//! so the order here is free to change.

use std::sync::{Arc, Mutex};

use crate::gfx::image::Scaler;

pub struct Background {
    pub name: &'static str,
    kind: Kind,
}

enum Kind {
    /// Colour anchors as `(x, y, 0xRRGGBB)`, with x and y in 0..=1.
    Mesh(&'static [(f32, f32, u32)]),
    /// A WebP file.
    Image(&'static [u8]),
}

macro_rules! scene {
    ($name:literal, $file:literal) => {
        Background {
            name: $name,
            kind: Kind::Image(include_bytes!(concat!("../assets/backgrounds/", $file))),
        }
    };
}

pub static CATALOG: &[Background] = &[
    // The sea the app is named after.
    scene!("Forest", "forest.webp"),
    scene!("Shoal", "shoal.webp"),
    scene!("Jellies", "jellies.webp"),
    scene!("Coral", "coral.webp"),
    scene!("Tidepool", "tidepool.webp"),
    // Elsewhere.
    scene!("Bubbles", "bubbles.webp"),
    scene!("Clouds", "clouds.webp"),
    scene!("Sprinkles", "sprinkles.webp"),
    scene!("Planets", "planets.webp"),
    scene!("Neon", "neon.webp"),
    // Surfaces and still lifes.
    scene!("Silk", "silk.webp"),
    scene!("Reef", "reef.webp"),
    scene!("Glass", "glass.webp"),
    scene!("Blocks", "blocks.webp"),
    scene!("Orbs", "orbs.webp"),
    scene!("Dunes", "dunes.webp"),
    // Brand first among the gradients: deep kelp greens into teal.
    Background {
        name: "Kelp",
        kind: Kind::Mesh(&[
            (0.0, 0.0, 0x0A3A2E),
            (1.0, 0.1, 0x1FA67A),
            (0.85, 1.0, 0x0E5C78),
            (0.1, 0.95, 0x2DD4BF),
        ]),
    },
    Background {
        name: "Tide",
        kind: Kind::Mesh(&[
            (0.0, 0.1, 0x0B1E4A),
            (1.0, 0.0, 0x2563EB),
            (0.9, 1.0, 0x7C5CFF),
            (0.1, 1.0, 0x38BDF8),
        ]),
    },
    Background {
        name: "Dusk",
        kind: Kind::Mesh(&[
            (0.0, 0.0, 0x1E1038),
            (1.0, 0.15, 0x7C3AED),
            (0.8, 1.0, 0xEC4899),
            (0.05, 0.9, 0x4338CA),
        ]),
    },
    Background {
        name: "Ember",
        kind: Kind::Mesh(&[
            (0.0, 0.0, 0x4A0E1B),
            (1.0, 0.0, 0xE5484D),
            (1.0, 1.0, 0xFFB14A),
            (0.0, 1.0, 0xC2410C),
        ]),
    },
    Background {
        name: "Mint",
        kind: Kind::Mesh(&[
            (0.0, 0.0, 0xE9FFF6),
            (1.0, 0.0, 0xA7F3D0),
            (1.0, 1.0, 0xBAE6FD),
            (0.0, 1.0, 0xF0FDFA),
        ]),
    },
    Background {
        name: "Sand",
        kind: Kind::Mesh(&[
            (0.0, 0.0, 0xFBF4E8),
            (1.0, 0.0, 0xF6DDB8),
            (1.0, 1.0, 0xEEC5A6),
            (0.0, 1.0, 0xFFF9F0),
        ]),
    },
    Background {
        name: "Slate",
        kind: Kind::Mesh(&[
            (0.0, 0.0, 0x101216),
            (1.0, 0.0, 0x262A33),
            (1.0, 1.0, 0x3B4150),
            (0.0, 1.0, 0x181B21),
        ]),
    },
    Background {
        name: "Paper",
        kind: Kind::Mesh(&[(0.5, 0.5, 0xF3F4F6)]),
    },
    Background {
        name: "Ink",
        kind: Kind::Mesh(&[(0.5, 0.5, 0x111216)]),
    },
];

pub fn get(id: u8) -> Option<&'static Background> {
    (id as usize).checked_sub(1).and_then(|i| CATALOG.get(i))
}

/// Render background `id` as opaque BGRx at `w` x `h`. Unknown ids give a
/// neutral dark fill rather than failing.
pub fn render(id: u8, w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![0u8; w as usize * h as usize * 4];
    let painted = match get(id).map(|b| &b.kind) {
        Some(Kind::Mesh(anchors)) => {
            render_mesh(anchors, &mut out, w, h);
            true
        }
        Some(Kind::Image(file)) => render_image(id, file, &mut out, w, h),
        None => false,
    };
    if !painted {
        fill(&mut out, [0x16, 0x12, 0x11]);
    }
    out
}

/// A small picture of background `id` for the picker. Unlike [`render`],
/// a scene is shown whole, squeezed to the swatch's shape: its interest is
/// at the edges, which a centred crop would cut off.
pub fn thumbnail(id: u8, w: u32, h: u32) -> Vec<u8> {
    if let Some(Background {
        kind: Kind::Image(file),
        ..
    }) = get(id)
        && let Some(picture) = decoded(id, file)
    {
        let mut out = Vec::new();
        Scaler::new().downscale(&picture.2, picture.0, picture.1, &mut out, w, h);
        if out.len() == w as usize * h as usize * 4 {
            return out;
        }
    }
    render(id, w, h)
}

fn fill(out: &mut [u8], bgr: [u8; 3]) {
    for px in out.chunks_exact_mut(4) {
        px.copy_from_slice(&[bgr[0], bgr[1], bgr[2], 255]);
    }
}

fn to_linear(c: u8) -> f32 {
    (c as f32 / 255.0).powf(2.2)
}

/// Blend the anchors in linear light on a coarse grid, then upsample with
/// noise. Linear-light blending keeps the midpoints between two saturated
/// colours bright instead of muddy; the noise hides 8-bit banding.
fn render_mesh(anchors: &[(f32, f32, u32)], out: &mut [u8], w: u32, h: u32) {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 {
        return;
    }
    // The blend is very smooth, so a small grid is plenty.
    let gw = w.clamp(2, 48);
    let gh = h.clamp(2, 48);
    let aspect = w as f32 / h as f32;
    let colors: Vec<[f32; 3]> = anchors
        .iter()
        .map(|a| {
            [
                to_linear((a.2 >> 16) as u8),
                to_linear((a.2 >> 8) as u8),
                to_linear(a.2 as u8),
            ]
        })
        .collect();
    let mut grid = vec![[0f32; 3]; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            let (u, v) = (gx as f32 / (gw - 1) as f32, gy as f32 / (gh - 1) as f32);
            let mut acc = [0f32; 3];
            let mut total = 0f32;
            for (a, c) in anchors.iter().zip(&colors) {
                // Distances in a square space so blobs stay round on wide
                // canvases.
                let dx = (u - a.0) * aspect.max(1.0);
                let dy = (v - a.1) / aspect.min(1.0);
                let weight = 1.0 / (dx * dx + dy * dy + 0.03).powi(2);
                for k in 0..3 {
                    acc[k] += c[k] * weight;
                }
                total += weight;
            }
            grid[gy * gw + gx] = [acc[0] / total, acc[1] / total, acc[2] / total];
        }
    }

    // Linear → sRGB through a table.
    const N: usize = 2048;
    let mut srgb = [0f32; N + 1];
    for (i, v) in srgb.iter_mut().enumerate() {
        *v = (i as f32 / N as f32).powf(1.0 / 2.2) * 255.0;
    }

    // Where each output column falls between grid columns.
    let columns: Vec<(usize, f32)> = (0..w)
        .map(|x| {
            let fx = x as f32 / (w - 1).max(1) as f32 * (gw - 1) as f32;
            let x0 = (fx as usize).min(gw - 2);
            (x0 * 3, fx - x0 as f32)
        })
        .collect();
    // One grid row blended vertically, reused across the whole pixel row:
    // three interpolations per pixel instead of nine.
    let mut line = vec![0f32; gw * 3];
    for (y, row) in out.chunks_exact_mut(w * 4).enumerate() {
        let fy = y as f32 / (h - 1).max(1) as f32 * (gh - 1) as f32;
        let y0 = (fy as usize).min(gh - 2);
        let ty = fy - y0 as f32;
        for (gx, cell) in line.chunks_exact_mut(3).enumerate() {
            let (top, bottom) = (grid[y0 * gw + gx], grid[(y0 + 1) * gw + gx]);
            for k in 0..3 {
                // Pre-scaled to table units.
                cell[k] = (top[k] + (bottom[k] - top[k]) * ty).clamp(0.0, 1.0) * N as f32;
            }
        }
        for ((px, &(x0, tx)), x) in row.chunks_exact_mut(4).zip(&columns).zip(0u32..) {
            let (a, b) = (&line[x0..x0 + 3], &line[x0 + 3..x0 + 6]);
            // +0.5 so the cast below rounds; the noise is centred on zero.
            let noise = hash_noise(x, y as u32);
            for k in 0..3 {
                let lin = a[k] + (b[k] - a[k]) * tx;
                let v = srgb[(lin as usize).min(N)] + noise;
                // Buffer order is B, G, R. A float-to-u8 cast saturates.
                px[2 - k] = v as u8;
            }
            px[3] = 255;
        }
    }
}

/// Cheap deterministic noise in 0..1 (so renders are reproducible).
#[inline]
fn hash_noise(x: u32, y: u32) -> f32 {
    let mut n = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
    n ^= n >> 15;
    n = n.wrapping_mul(0x2C1B_3C6D);
    n ^= n >> 12;
    (n & 0xFFFF) as f32 * (1.0 / 65536.0)
}

/// A decoded picture: width, height, BGRx pixels.
type Decoded = (u32, u32, Vec<u8>);

/// The picture decoded last. A background's plate is rebuilt on every step
/// of a slider drag, and decoding takes far longer than scaling; one slot
/// is enough because only one background is in use at a time.
static LAST_DECODED: Mutex<Option<(u8, Arc<Decoded>)>> = Mutex::new(None);

fn decoded(id: u8, file: &[u8]) -> Option<Arc<Decoded>> {
    if let Some((cached, picture)) = &*LAST_DECODED.lock().unwrap()
        && *cached == id
    {
        return Some(picture.clone());
    }
    // Decoded outside the lock: other threads need not wait for it.
    let picture = Arc::new(decode_webp(file)?);
    *LAST_DECODED.lock().unwrap() = Some((id, picture.clone()));
    Some(picture)
}

fn decode_webp(file: &[u8]) -> Option<Decoded> {
    use libwebp_sys as webp;
    let (mut w, mut h) = (0, 0);
    // SAFETY: both calls read only `file`; the second writes at most the
    // `pixels.len()` bytes it is told about, and reports failure as null.
    unsafe {
        if webp::WebPGetInfo(file.as_ptr(), file.len(), &mut w, &mut h) == 0 || w <= 0 || h <= 0 {
            return None;
        }
        let mut pixels = vec![0u8; w as usize * h as usize * 4];
        let done = webp::WebPDecodeBGRAInto(
            file.as_ptr(),
            file.len(),
            pixels.as_mut_ptr(),
            pixels.len(),
            w * 4,
        );
        (!done.is_null()).then_some((w as u32, h as u32, pixels))
    }
}

/// Scale a bundled picture to cover `w` x `h`.
fn render_image(id: u8, file: &[u8], out: &mut [u8], w: u32, h: u32) -> bool {
    if w == 0 || h == 0 {
        return true;
    }
    let Some(picture) = decoded(id, file) else {
        return false;
    };
    let (iw, ih, pixels) = (picture.0, picture.1, &picture.2);
    // Largest centred part of the picture with the canvas's shape.
    let scale = (iw as f64 / w as f64).min(ih as f64 / h as f64);
    let (cw, ch) = (
        ((w as f64 * scale) as u32).clamp(1, iw),
        ((h as f64 * scale) as u32).clamp(1, ih),
    );
    let (cx, cy) = ((iw - cw) / 2, (ih - ch) / 2);
    if cw >= w && ch >= h {
        return Scaler::new().downscale_into(
            pixels,
            iw,
            ih,
            (cx, cy, cw, ch),
            out,
            w,
            h,
            (0, 0, w, h),
        );
    }
    // A canvas larger than the picture: these are soft images, and a
    // smooth enlargement of them is indistinguishable from the original.
    let mut part = Vec::with_capacity((cw * ch * 4) as usize);
    for y in 0..ch {
        let at = (((cy + y) * iw + cx) * 4) as usize;
        part.extend_from_slice(&pixels[at..at + (cw * 4) as usize]);
    }
    upscale_bilinear(&part, cw, ch, out, w, h);
    true
}

/// Bilinear enlargement; only ever used on soft background images.
fn upscale_bilinear(src: &[u8], sw: u32, sh: u32, out: &mut [u8], w: u32, h: u32) {
    let (sw, sh, w, h) = (sw as usize, sh as usize, w as usize, h as usize);
    for y in 0..h {
        let fy = (y as f32 + 0.5) * sh as f32 / h as f32 - 0.5;
        let y0 = (fy.max(0.0) as usize).min(sh - 1);
        let y1 = (y0 + 1).min(sh - 1);
        let ty = (fy - y0 as f32).clamp(0.0, 1.0);
        for x in 0..w {
            let fx = (x as f32 + 0.5) * sw as f32 / w as f32 - 0.5;
            let x0 = (fx.max(0.0) as usize).min(sw - 1);
            let x1 = (x0 + 1).min(sw - 1);
            let tx = (fx - x0 as f32).clamp(0.0, 1.0);
            let o = (y * w + x) * 4;
            for k in 0..3 {
                let p = |xx: usize, yy: usize| src[(yy * sw + xx) * 4 + k] as f32;
                let top = p(x0, y0) + (p(x1, y0) - p(x0, y0)) * tx;
                let bottom = p(x0, y1) + (p(x1, y1) - p(x0, y1)) * tx;
                out[o + k] = (top + (bottom - top) * ty).round() as u8;
            }
            out[o + 3] = 255;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_background_renders_opaque_pixels_at_any_shape() {
        for id in 1..=CATALOG.len() as u8 {
            for (w, h) in [(64u32, 36u32), (37, 91), (1, 1), (2, 2)] {
                let px = render(id, w, h);
                assert_eq!(
                    px.len(),
                    (w * h * 4) as usize,
                    "{} at {w}x{h}",
                    CATALOG[id as usize - 1].name
                );
                assert!(px.chunks_exact(4).all(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn mesh_corners_take_their_anchor_colours() {
        // "Tide" anchors a deep navy at the top-left.
        let id = CATALOG.iter().position(|b| b.name == "Tide").unwrap() as u8 + 1;
        let px = render(id, 200, 120);
        let (b, g, r) = (px[0] as i32, px[1] as i32, px[2] as i32);
        assert!(
            (r - 0x0B).abs() < 24 && (g - 0x1E).abs() < 24 && (b - 0x4A).abs() < 40,
            "{r} {g} {b}"
        );
    }

    #[test]
    fn gradients_are_dithered_not_banded() {
        // Along a row of a smooth gradient, neighbouring pixels should not
        // sit in long runs of one identical value.
        let id = CATALOG.iter().position(|b| b.name == "Kelp").unwrap() as u8 + 1;
        let px = render(id, 512, 64);
        let row: Vec<u8> = (0..512).map(|x| px[(32 * 512 + x) * 4 + 1]).collect();
        let longest = row
            .chunk_by(|a, b| a == b)
            .map(|run| run.len())
            .max()
            .unwrap();
        assert!(longest < 40, "run of {longest} identical pixels");
    }

    #[test]
    fn rendered_scenes_decode_and_cover_any_canvas() {
        for (i, background) in CATALOG.iter().enumerate() {
            let Kind::Image(file) = background.kind else {
                continue;
            };
            let (w, h, pixels) =
                decode_webp(file).unwrap_or_else(|| panic!("{} does not decode", background.name));
            assert!(w >= 1280 && h >= 720, "{} is only {w}x{h}", background.name);
            assert_eq!(pixels.len(), (w * h * 4) as usize);
            // Wide, tall, and larger than the picture itself.
            for (cw, ch) in [(800u32, 200u32), (200, 800), (w + 300, h + 100)] {
                let out = render(i as u8 + 1, cw, ch);
                assert_eq!(out.len(), (cw * ch * 4) as usize);
                let first = &out[..3];
                assert!(
                    out.chunks_exact(4).any(|p| &p[..3] != first),
                    "{} rendered flat",
                    background.name
                );
                assert!(out.chunks_exact(4).all(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn thumbnails_have_the_size_asked_for() {
        for id in 0..=CATALOG.len() as u8 + 1 {
            for (w, h) in [(36u32, 36u32), (72, 72), (5, 9)] {
                let px = thumbnail(id, w, h);
                assert_eq!(px.len(), (w * h * 4) as usize);
                assert!(px.chunks_exact(4).all(|p| p[3] == 255));
            }
        }
    }

    #[test]
    fn names_are_unique() {
        for (i, a) in CATALOG.iter().enumerate() {
            assert!(
                CATALOG[i + 1..]
                    .iter()
                    .all(|b| !b.name.eq_ignore_ascii_case(a.name)),
                "{} twice",
                a.name
            );
        }
    }

    #[test]
    fn unknown_ids_fall_back_instead_of_failing() {
        assert!(get(0).is_none());
        assert_eq!(render(250, 4, 4).len(), 64);
    }
}
