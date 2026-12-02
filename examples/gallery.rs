//! Renders design-system specimens to a PNG for visual review.
//!
//!     cargo run --example gallery -- /path/to/out.png [scale]

use heartkelp::gfx::{
    Canvas, Color, Fonts, Icon, Point, Rect, TextStyle, Weight, draw_icon, pt, rect,
};
use heartkelp::theme::{self, neutral};
use heartkelp::ui::Align;
use heartkelp::ui::widgets::{Look, draw_key_hints, draw_label, draw_ring, draw_slider};

fn main() {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "gallery.png".into());
    let scale: f32 = std::env::args()
        .nth(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1.0);
    let (lw, lh) = (980.0f32, 1090.0f32);
    let (w, h) = ((lw * scale) as u32, (lh * scale) as u32);
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let mut fonts = Fonts::new();
    {
        let mut c = Canvas::new(&mut buf, w, h, scale);
        c.clear(theme::BG);
        specimen(&mut c, &mut fonts);
    }
    write_png(&out, &buf, w, h);
    println!("wrote {out} ({w}x{h})");
}

fn text(c: &mut Canvas, f: &mut Fonts, s: &str, style: TextStyle, at: Point, color: Color) -> f32 {
    let l = f.layout(s, style, c.scale());
    f.draw(c, &l, at, color);
    l.width
}

fn specimen(c: &mut Canvas, f: &mut Fonts) {
    let mut y = 36.0;
    // --- Type ramp
    let ramp: [(&str, TextStyle, &str); 8] = [
        (
            "CAPTION 11/500",
            theme::CAPTION,
            "Frames per second  Countdown  0:00.0  0:05.0  0:10.0",
        ),
        (
            "LABEL 12/500",
            theme::LABEL,
            "Screen  Region  1280 × 720  Show in Files",
        ),
        (
            "BODY 13/400",
            theme::BODY,
            "Drag to select a region. Press Esc to cancel.",
        ),
        (
            "BODY_STRONG 13/600",
            theme::BODY_STRONG,
            "Record  Stop  Export GIF  Discard",
        ),
        (
            "BODY_NUM 13/500 tnum",
            theme::BODY_NUM,
            "00:12.4   0:04.2 / 0:12.4   1280 × 720",
        ),
        ("TITLE 15/600", theme::TITLE, "Heartkelp recording"),
        ("DISPLAY_NUM 22/600", theme::DISPLAY_NUM, "00:12.4"),
        (
            "32/700",
            TextStyle::new(32.0, Weight::Bold),
            "Heartkelp 0123456789",
        ),
    ];
    for (name, style, sample) in ramp {
        text(
            c,
            f,
            name,
            theme::CAPTION,
            pt(24.0, y),
            theme::TEXT_TERTIARY,
        );
        text(c, f, sample, style, pt(190.0, y), theme::TEXT);
        y += style.size.max(13.0) + 16.0;
    }

    // --- Hinted vs unhinted, light and dark text
    y += 8.0;
    for hint in [true, false] {
        f.set_hinting(hint);
        text(
            c,
            f,
            if hint { "hinted" } else { "unhinted" },
            theme::CAPTION,
            pt(24.0, y),
            theme::TEXT_TERTIARY,
        );
        let mut x = 190.0;
        for style in [
            theme::CAPTION,
            theme::LABEL,
            theme::BODY,
            theme::BODY_STRONG,
        ] {
            x += text(
                c,
                f,
                "The quick brown fox jumps 0123456789",
                style,
                pt(x, y),
                theme::TEXT,
            ) + 18.0;
            if x > 900.0 {
                break;
            }
        }
        y += 22.0;
        c.fill_rrect(rect(190.0, y - 14.0, 640.0, 22.0), 6.0, neutral::N100);
        text(
            c,
            f,
            "Dark on light: Export GIF  1280 × 720  00:12.4  Region",
            theme::BODY,
            pt(198.0, y + 1.0),
            neutral::N900,
        );
        text(
            c,
            f,
            "Semibold Record",
            theme::BODY_STRONG,
            pt(560.0, y + 1.0),
            neutral::N900,
        );
        y += 28.0;
    }
    f.set_hinting(true);

    // --- Neutral ramp + semantic colours
    y += 6.0;
    let swatches = [
        neutral::N950,
        neutral::N900,
        neutral::N850,
        neutral::N800,
        neutral::N750,
        neutral::N700,
        neutral::N600,
        neutral::N500,
        neutral::N400,
        neutral::N300,
        neutral::N200,
        neutral::N100,
        neutral::N50,
    ];
    for (i, col) in swatches.iter().enumerate() {
        let r = rect(24.0 + i as f32 * 44.0, y, 40.0, 28.0);
        c.fill_rrect(r, 6.0, *col);
        c.stroke_rrect(r, 6.0, 1.0, theme::HAIRLINE);
    }
    for (i, col) in [
        theme::ACCENT,
        theme::ACCENT_HOVER,
        theme::ACCENT_PRESSED,
        theme::RECORD,
        theme::RECORD_HOVER,
        theme::RECORD_PRESSED,
        theme::WARNING,
    ]
    .iter()
    .enumerate()
    {
        c.fill_rrect(rect(620.0 + i as f32 * 44.0, y, 40.0, 28.0), 6.0, *col);
    }
    y += 48.0;

    // --- Icons at 16, 20, 32
    let icons = [
        Icon::Screen,
        Icon::Region,
        Icon::Record,
        Icon::Stop,
        Icon::Play,
        Icon::Pause,
        Icon::Settings,
        Icon::Close,
        Icon::Check,
        Icon::ChevronDown,
        Icon::Back,
        Icon::Folder,
        Icon::Copy,
        Icon::Trash,
        Icon::Pointer,
        Icon::Timer,
        Icon::Save,
        Icon::Plus,
        Icon::Reset,
        Icon::Grip,
        Icon::Alert,
    ];
    let more = [Icon::Undo, Icon::Redo, Icon::External, Icon::Slash];
    for (i, icon) in more.iter().enumerate() {
        // The newer ones, on a second line at the native size.
        let cell = rect(24.0 + i as f32 * 44.0, y + 132.0, 40.0, 40.0);
        c.fill_rrect(cell.centered(32.0, 32.0), theme::R_MD, theme::CONTROL);
        draw_icon(c, *icon, cell, 16.0, theme::TEXT);
    }
    for (row, size) in [16.0f32, 20.0, 32.0].into_iter().enumerate() {
        for (i, icon) in icons.iter().enumerate() {
            let cell = rect(24.0 + i as f32 * 44.0, y, 40.0, 40.0);
            if row == 0 {
                c.fill_rrect(cell.centered(32.0, 32.0), theme::R_MD, theme::CONTROL);
            }
            draw_icon(c, *icon, cell, size, theme::TEXT);
        }
        y += 44.0;
    }

    // --- Floating panel with shadow, hairline and controls
    y += 44.0 + 16.0;
    let panel = rect(40.0, y, 480.0, 48.0);
    c.fill_rect(rect(0.0, y - 20.0, 980.0, 130.0), Color::hex(0x3A5A7A));
    c.shadow(
        panel,
        theme::R_WINDOW,
        theme::SHADOW_AMBIENT.blur,
        theme::SHADOW_AMBIENT.dy,
        theme::SHADOW_AMBIENT.color,
    );
    c.shadow(
        panel,
        theme::R_WINDOW,
        theme::SHADOW_KEY.blur,
        theme::SHADOW_KEY.dy,
        theme::SHADOW_KEY.color,
    );
    c.fill_rrect(panel, theme::R_WINDOW, theme::BG);
    c.stroke_rrect(panel, theme::R_WINDOW, 1.0, theme::HAIRLINE);
    // segmented
    let seg = rect(panel.x + 8.0, panel.y + 8.0, 172.0, 32.0);
    c.fill_rrect(seg, theme::R_MD, neutral::N900);
    let active = rect(seg.x + 2.0, seg.y + 2.0, 84.0, 28.0);
    c.fill_rrect(active, theme::R_SM, theme::CONTROL_PRESSED);
    draw_icon(
        c,
        Icon::Screen,
        rect(active.x + 10.0, active.y, 16.0, 28.0),
        16.0,
        theme::TEXT,
    );
    let l = f.layout("Screen", theme::LABEL, c.scale());
    f.draw(
        c,
        &l,
        pt(active.x + 32.0, active.cy() + l.cap_height / 2.0),
        theme::TEXT,
    );
    let inactive = rect(seg.x + 86.0, seg.y + 2.0, 84.0, 28.0);
    draw_icon(
        c,
        Icon::Region,
        rect(inactive.x + 10.0, inactive.y, 16.0, 28.0),
        16.0,
        theme::TEXT_SECONDARY,
    );
    let l = f.layout("Region", theme::LABEL, c.scale());
    f.draw(
        c,
        &l,
        pt(inactive.x + 32.0, inactive.cy() + l.cap_height / 2.0),
        theme::TEXT_SECONDARY,
    );
    // record button
    let rec = rect(
        panel.right() - 8.0 - 32.0 - 4.0 - 32.0 - 8.0 - 96.0,
        panel.y + 8.0,
        96.0,
        32.0,
    );
    c.fill_rrect(rec, 16.0, theme::RECORD);
    c.fill_circle(pt(rec.x + 18.0, rec.cy()), 5.0, theme::ON_RECORD);
    let l = f.layout("Record", theme::BODY_STRONG, c.scale());
    f.draw(
        c,
        &l,
        pt(rec.x + 32.0, rec.cy() + l.cap_height / 2.0),
        theme::ON_RECORD,
    );
    // icon buttons
    let gear = rect(
        panel.right() - 8.0 - 32.0 - 4.0 - 32.0,
        panel.y + 8.0,
        32.0,
        32.0,
    );
    c.fill_rrect(gear, theme::R_MD, theme::CONTROL_HOVER);
    draw_icon(c, Icon::Settings, gear, 16.0, theme::TEXT);
    let close = rect(panel.right() - 8.0 - 32.0, panel.y + 8.0, 32.0, 32.0);
    draw_icon(c, Icon::Close, close, 16.0, theme::TEXT_SECONDARY);
    // accent button
    let ok = rect(560.0, y + 8.0, 120.0, 32.0);
    c.shadow(ok, 8.0, 12.0, 4.0, Color::rgba(0, 0, 0, 90));
    c.fill_rrect(ok, theme::R_MD, theme::ACCENT);
    let l = f.layout("Export GIF", theme::BODY_STRONG, c.scale());
    f.draw(
        c,
        &l,
        pt(ok.cx() - l.width / 2.0, ok.cy() + l.cap_height / 2.0),
        theme::ON_ACCENT,
    );
    // HUD pill
    let hud = rect(720.0, y + 6.0, 200.0, 36.0);
    c.shadow(hud, 18.0, 20.0, 6.0, Color::rgba(0, 0, 0, 110));
    c.fill_rrect(hud, 18.0, theme::BG);
    c.stroke_rrect(hud, 18.0, 1.0, theme::HAIRLINE_STRONG);
    c.fill_circle(pt(hud.x + 18.0, hud.cy()), 4.5, theme::RECORD);
    let l = f.layout("00:12.4", theme::BODY_NUM, c.scale());
    f.draw(
        c,
        &l,
        pt(hud.x + 32.0, hud.cy() + l.cap_height / 2.0),
        theme::TEXT,
    );
    draw_icon(
        c,
        Icon::Pause,
        rect(hud.right() - 72.0, hud.y, 32.0, 36.0),
        16.0,
        theme::TEXT,
    );
    draw_icon(
        c,
        Icon::Stop,
        rect(hud.right() - 38.0, hud.y, 32.0, 36.0),
        16.0,
        theme::RECORD,
    );
    let _ = Rect::ZERO;

    // --- Editor controls: sliders, progress ring, key hints, backgrounds
    y += 130.0;
    for (i, (value, look)) in [
        (0.25, Look::REST),
        (
            0.6,
            Look {
                hover: 1.0,
                press: 0.0,
                enabled: true,
            },
        ),
        (
            0.45,
            Look {
                hover: 0.0,
                press: 0.0,
                enabled: false,
            },
        ),
    ]
    .into_iter()
    .enumerate()
    {
        draw_slider(c, rect(24.0, y + i as f32 * 28.0, 180.0, 28.0), value, look);
    }
    for (i, fraction) in [0.0, 0.33, 0.8, 1.0].into_iter().enumerate() {
        let at = pt(270.0 + i as f32 * 84.0, y + 42.0);
        draw_ring(c, at, 30.0, 5.0, fraction, theme::ACCENT);
        let label = format!("{}%", (fraction * 100.0) as u32);
        draw_label(
            c,
            f,
            rect(at.x - 30.0, at.y - 30.0, 60.0, 60.0),
            &label,
            theme::BODY_NUM,
            theme::TEXT,
            Align::Center,
        );
    }
    draw_key_hints(
        c,
        f,
        rect(600.0, y, 340.0, 28.0),
        &[("Enter", "record"), ("Esc", "cancel")],
    );
    draw_key_hints(
        c,
        f,
        rect(600.0, y + 36.0, 340.0, 28.0),
        &[("Space", "play"), ("I", "trim start"), ("O", "trim end")],
    );
    y += 100.0;
    // Every background, as the picker shows it.
    let size = (36.0 * c.scale()).round() as u32;
    for id in 1..=heartkelp::backgrounds::CATALOG.len() {
        let (column, row) = ((id - 1) % 13, (id - 1) / 13);
        let cell = rect(
            24.0 + column as f32 * 72.0,
            y + row as f32 * 62.0,
            36.0,
            36.0,
        );
        let pixels = heartkelp::backgrounds::thumbnail(id as u8, size, size);
        c.blit(&pixels, size, size, pt(cell.x, cell.y));
        c.round_corners(cell, theme::R_SM, theme::BG);
        c.stroke_rrect(cell, theme::R_SM, 1.0, theme::HAIRLINE);
        let name = heartkelp::backgrounds::CATALOG[id - 1].name;
        draw_label(
            c,
            f,
            rect(cell.x - 18.0, cell.bottom() + 2.0, 72.0, 16.0),
            name,
            theme::CAPTION,
            theme::TEXT_TERTIARY,
            Align::Center,
        );
    }
}

fn write_png(path: &str, bgra: &[u8], w: u32, h: u32) {
    let mut rgba = Vec::with_capacity(bgra.len());
    for p in bgra.chunks_exact(4) {
        rgba.extend_from_slice(&[p[2], p[1], p[0], p[3]]);
    }
    let file = std::io::BufWriter::new(std::fs::File::create(path).expect("create png"));
    let mut enc = png::Encoder::new(file, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .expect("png header")
        .write_image_data(&rgba)
        .expect("png data");
}
