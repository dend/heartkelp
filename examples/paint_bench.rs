//! Times the building blocks of a window repaint.
use std::time::Instant;

use heartkelp::gfx::{Canvas, Color, Fonts, rect};
use heartkelp::theme;
use heartkelp::ui::widgets::draw_panel;

fn time(name: &str, n: u32, mut f: impl FnMut()) {
    let t = Instant::now();
    for _ in 0..n {
        f();
    }
    println!(
        "{name:<34} {:>7.3} ms",
        t.elapsed().as_secs_f64() * 1e3 / n as f64
    );
}

fn main() {
    let scale: f32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1.0);
    let (lw, lh, m) = (760.0f32, 708.0f32, 32.0f32);
    let (w, h) = (
        ((lw + 2.0 * m) * scale) as u32,
        ((lh + 2.0 * m) * scale) as u32,
    );
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let mut fonts = Fonts::new();
    let panel = rect(m, m, lw, lh);
    println!("buffer {w}x{h} at scale {scale}");
    time("clear", 50, || {
        Canvas::new(&mut buf, w, h, scale).clear(Color::TRANSPARENT)
    });
    time("ambient shadow", 20, || {
        let s = &theme::SHADOW_AMBIENT;
        Canvas::new(&mut buf, w, h, scale).shadow(panel, theme::R_WINDOW, s.blur, s.dy, s.color)
    });
    time("key shadow", 20, || {
        let s = &theme::SHADOW_KEY;
        Canvas::new(&mut buf, w, h, scale).shadow(panel, theme::R_WINDOW, s.blur, s.dy, s.color)
    });
    time("panel fill (rounded)", 20, || {
        Canvas::new(&mut buf, w, h, scale).fill_rrect(panel, theme::R_WINDOW, theme::BG)
    });
    time("panel fill (plain rect)", 20, || {
        Canvas::new(&mut buf, w, h, scale).fill_rect(panel, theme::BG)
    });
    time("hairline stroke", 20, || {
        Canvas::new(&mut buf, w, h, scale).stroke_rrect(
            panel,
            theme::R_WINDOW,
            1.0,
            theme::HAIRLINE,
        )
    });
    time("draw_panel (all of the above)", 20, || {
        draw_panel(
            &mut Canvas::new(&mut buf, w, h, scale),
            panel,
            theme::R_WINDOW,
        )
    });
    let snapshot = buf.clone();
    time("restore cached backdrop (memcpy)", 50, || {
        buf.copy_from_slice(&snapshot)
    });
    let frame = vec![128u8; (720.0 * scale * 460.0 * scale) as usize * 4];
    time("blit 720x460 preview", 50, || {
        Canvas::new(&mut buf, w, h, scale).blit(
            &frame,
            (720.0 * scale) as u32,
            (460.0 * scale) as u32,
            heartkelp::gfx::pt(52.0, 90.0),
        )
    });
    time("well fill (rounded 728x460)", 20, || {
        Canvas::new(&mut buf, w, h, scale).fill_rrect(
            rect(48.0, 88.0, 728.0, 460.0),
            theme::R_LG,
            theme::BG_WELL,
        )
    });
    time("12 labels", 20, || {
        let mut c = Canvas::new(&mut buf, w, h, scale);
        for i in 0..12 {
            let l = fonts.layout("Recording 1280 × 720  0:12.4", theme::BODY, scale);
            fonts.draw(
                &mut c,
                &l,
                heartkelp::gfx::pt(60.0, 60.0 + i as f32 * 20.0),
                theme::TEXT,
            );
        }
    });
}
