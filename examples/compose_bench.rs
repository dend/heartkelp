//! Times the compositor (crop, scale, redactions, background) for the
//! shapes that matter: live preview and full-size export.
//!
//!   cargo run --release --example compose_bench
use std::time::Instant;

use heartkelp::compose::{Composer, Target};
use heartkelp::edit::{Edit, FrameStyle, PxRect, Zone, ZoneStyle};

fn frame(w: u32, h: u32) -> Vec<u8> {
    // Text-like detail: scaling cost does not depend on content, but the
    // result should not be trivially compressible either.
    let mut v = Vec::with_capacity((w * h * 4) as usize);
    let mut n = 0x1234_5678u32;
    for _ in 0..w * h {
        n ^= n << 13;
        n ^= n >> 17;
        n ^= n << 5;
        v.extend_from_slice(&[n as u8, (n >> 8) as u8, (n >> 16) as u8, 255]);
    }
    v
}

fn time(label: &str, source: (u32, u32), edit: &Edit, target: Target, even: bool) {
    let src = frame(source.0, source.1);
    let t = Instant::now();
    let mut composer = Composer::new(source, edit, target, even);
    let setup = t.elapsed().as_secs_f64() * 1e3;
    let mut out = Vec::new();
    composer.render(&src, &mut out);
    let runs = 30;
    let t = Instant::now();
    for _ in 0..runs {
        composer.render(&src, &mut out);
    }
    let per = t.elapsed().as_secs_f64() * 1e3 / runs as f64;
    let (w, h) = composer.layout().out;
    println!("{label:<46} {w:>4}x{h:<4}  setup {setup:6.2} ms   frame {per:6.2} ms");
}

fn main() {
    parts();
    let plain = FrameStyle {
        background: 0,
        ..FrameStyle::default()
    };
    let framed = FrameStyle {
        background: 3,
        ..FrameStyle::default()
    };
    let hd = (1920, 1080);
    let uhd = (3840, 2160);
    let region = (1927, 1224);
    let preview = Target::Fit {
        max_w: 960,
        max_h: 540,
    };
    let big_preview = Target::Fit {
        max_w: 1440,
        max_h: 810,
    };

    time(
        "1080p plain, preview (exact half)",
        hd,
        &Edit::new(1.0, plain),
        preview,
        false,
    );
    time(
        "1080p framed, preview",
        hd,
        &Edit::new(1.0, framed),
        preview,
        false,
    );
    time(
        "4K plain, preview",
        uhd,
        &Edit::new(1.0, plain),
        preview,
        false,
    );
    time(
        "4K framed, preview",
        uhd,
        &Edit::new(1.0, framed),
        preview,
        false,
    );
    time(
        "4K framed, large preview",
        uhd,
        &Edit::new(1.0, framed),
        big_preview,
        false,
    );
    time(
        "region framed, large preview",
        region,
        &Edit::new(1.0, framed),
        big_preview,
        false,
    );

    let mut busy = Edit::new(1.0, framed);
    busy.zones.push(Zone {
        rect: PxRect::new(200, 150, 600, 300),
        style: ZoneStyle::Blur,
    });
    busy.zones.push(Zone {
        rect: PxRect::new(1100, 600, 400, 200),
        style: ZoneStyle::Pixelate,
    });
    busy.crop = Some(PxRect::new(100, 60, 1700, 960));
    time(
        "1080p framed + crop + 2 zones, preview",
        hd,
        &busy,
        preview,
        false,
    );

    time(
        "1080p plain, export 100%",
        hd,
        &Edit::new(1.0, plain),
        Target::Scale(1.0),
        true,
    );
    time(
        "1080p framed, export 100%",
        hd,
        &Edit::new(1.0, framed),
        Target::Scale(1.0),
        true,
    );
    time(
        "1080p framed + crop + 2 zones, export 100%",
        hd,
        &busy,
        Target::Scale(1.0),
        true,
    );
    time(
        "1080p framed, export 75%",
        hd,
        &Edit::new(1.0, framed),
        Target::Scale(0.75),
        true,
    );
    time(
        "4K framed, export 100%",
        uhd,
        &Edit::new(1.0, framed),
        Target::Scale(1.0),
        true,
    );
    time(
        "4K framed, export 50%",
        uhd,
        &Edit::new(1.0, framed),
        Target::Scale(0.5),
        true,
    );
}

fn parts() {
    use heartkelp::gfx::{Canvas, Color, rect};
    for (w, h) in [(907u32, 540u32), (2076, 1236)] {
        let t = Instant::now();
        let mut plate = heartkelp::backgrounds::render(3, w, h);
        let mesh = t.elapsed().as_secs_f64() * 1e3;
        let (iw, ih) = (w as f32 * 0.92, h as f32 * 0.87);
        let r = rect((w as f32 - iw) / 2.0, (h as f32 - ih) / 2.0, iw, ih);
        let unit = (iw.min(ih) * 0.035).max(2.0);
        let t = Instant::now();
        let mut canvas = Canvas::new(&mut plate, w, h, 1.0);
        canvas.shadow(r, 20.0, unit * 2.2, unit * 0.7, Color::rgba(0, 0, 0, 72));
        let wide = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        canvas.shadow(r, 20.0, unit * 0.5, unit * 0.15, Color::rgba(0, 0, 0, 42));
        let tight = t.elapsed().as_secs_f64() * 1e3;
        println!(
            "plate {w}x{h}: mesh {mesh:.2} ms, wide shadow {wide:.2} ms, tight shadow {tight:.2} ms"
        );
    }
}
