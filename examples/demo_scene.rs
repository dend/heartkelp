//! A made-up application window to point the recorder at.
//!
//! Everything in it is invented: the product, the numbers, the "API key".
//! It exists so screenshots and demo recordings for the README can be made
//! without anything real on screen. It moves a little (a live chart, a
//! ticking counter) so recordings of it are not a still picture, and it
//! shows a secret-looking value so there is something to blur.
//!
//!   cargo run --release --example demo_scene
use heartkelp::gfx::{Canvas, Color, Fonts, Icon, Rect, TextStyle, Weight, draw_icon, pt, rect};
use heartkelp::platform::{BTN_LEFT, Driver, Event, Frame, SurfaceId, WindowOptions, Wl};
use heartkelp::ui::Align;
use heartkelp::ui::widgets::draw_label;
use tiny_skia::PathBuilder;

const SIZE: (u32, u32) = (920, 580);
const MARGIN: u32 = 32;

const BG: Color = Color::hex(0xF5F6F8);
const SIDEBAR: Color = Color::hex(0xECEEF2);
const CARD: Color = Color::hex(0xFFFFFF);
const LINE: Color = Color::hex(0xE2E5EA);
const TEXT: Color = Color::hex(0x1A1E26);
const MUTED: Color = Color::hex(0x6A7280);
const FAINT: Color = Color::hex(0x9AA1AD);
const BLUE: Color = Color::hex(0x2F6FED);
const GREEN: Color = Color::hex(0x16915A);

const SMALL: TextStyle = TextStyle::new(11.0, Weight::Medium);
const LABEL: TextStyle = TextStyle::new(12.0, Weight::Medium);
const BODY: TextStyle = TextStyle::new(13.0, Weight::Regular);
const STRONG: TextStyle = TextStyle::new(13.0, Weight::Semibold);
const HEADING: TextStyle = TextStyle::new(20.0, Weight::Semibold);
const FIGURE: TextStyle = TextStyle::new(24.0, Weight::Semibold).tabular();
const CODE: TextStyle = TextStyle::new(13.0, Weight::Medium).tabular();

struct Scene {
    fonts: Fonts,
}

/// `12480` as `12,480`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn card(c: &mut Canvas, r: Rect) {
    c.fill_rrect(r, 10.0, CARD);
    c.stroke_rrect(r, 10.0, 1.0, LINE);
}

fn draw(c: &mut Canvas, f: &mut Fonts, size: (f32, f32), t: f64) {
    let window = rect(0.0, 0.0, size.0, size.1);
    c.shadow(window, 12.0, 28.0, 10.0, Color::rgba(0, 0, 0, 70));
    c.shadow(window, 12.0, 6.0, 2.0, Color::rgba(0, 0, 0, 50));
    c.fill_rrect(window, 12.0, BG);

    // --- Sidebar --------------------------------------------------------------
    let mut body = window;
    let side = body.cut_left(184.0);
    c.fill_rrect_corners(side, [12.0, 0.0, 0.0, 12.0], SIDEBAR);
    c.fill_rect(rect(side.right() - 1.0, 0.0, 1.0, size.1), LINE);
    let mark = rect(20.0, 20.0, 24.0, 24.0);
    c.fill_rrect(mark, 7.0, BLUE);
    c.fill_circle(pt(mark.cx(), mark.cy()), 5.0, Color::WHITE);
    draw_label(
        c,
        f,
        rect(54.0, 20.0, 110.0, 24.0),
        "Console",
        STRONG,
        TEXT,
        Align::Left,
    );
    let items = [
        (Icon::Screen, "Overview"),
        (Icon::Folder, "Projects"),
        (Icon::Timer, "Activity"),
        (Icon::Pointer, "Members"),
        (Icon::Settings, "Settings"),
    ];
    for (i, (icon, name)) in items.iter().enumerate() {
        let row = rect(12.0, 68.0 + i as f32 * 36.0, side.w - 24.0, 32.0);
        let selected = i == 0;
        if selected {
            c.fill_rrect(row, 8.0, CARD);
            c.stroke_rrect(row, 8.0, 1.0, LINE);
        }
        let ink = if selected { TEXT } else { MUTED };
        draw_icon(c, *icon, rect(row.x + 10.0, row.y, 16.0, row.h), 16.0, ink);
        draw_label(
            c,
            f,
            rect(row.x + 36.0, row.y, row.w - 44.0, row.h),
            name,
            LABEL,
            ink,
            Align::Left,
        );
    }

    // --- Header ---------------------------------------------------------------
    let mut main = body.inset(24.0);
    let mut head = main.cut_top(32.0);
    main.cut_top(20.0);
    draw_label(c, f, head, "Overview", HEADING, TEXT, Align::Left);
    let range = head.cut_right(112.0).vcenter(28.0);
    c.fill_rrect(range, 8.0, CARD);
    c.stroke_rrect(range, 8.0, 1.0, LINE);
    draw_label(c, f, range, "Last 7 days", LABEL, MUTED, Align::Center);

    // --- Figures --------------------------------------------------------------
    let mut figures = main.cut_top(92.0);
    main.cut_top(16.0);
    let gap = 16.0;
    let w = ((figures.w - 2.0 * gap) / 3.0).floor();
    // The first one ticks up a few times a second, like live traffic.
    let visits = 12_480 + (t * 3.0) as u64;
    let stats = [
        ("Visits", grouped(visits), "+4.2%"),
        ("Sign-ups", grouped(842), "+1.8%"),
        ("Median response", "184 ms".to_owned(), "-6 ms"),
    ];
    for (name, value, delta) in stats {
        let r = figures.cut_left(w);
        figures.cut_left(gap);
        card(c, r);
        let mut inner = r.inset(16.0);
        draw_label(c, f, inner.cut_top(16.0), name, LABEL, MUTED, Align::Left);
        inner.cut_top(8.0);
        let row = inner.cut_top(30.0);
        let value_w = draw_label(c, f, row, &value, FIGURE, TEXT, Align::Left);
        let chip = rect(row.x + value_w + 10.0, row.y + 6.0, 52.0, 20.0);
        c.fill_rrect(chip, 6.0, GREEN.with_alpha(0.12));
        draw_label(c, f, chip, delta, SMALL, GREEN, Align::Center);
    }

    // --- Chart ----------------------------------------------------------------
    let key_card = main.cut_bottom(76.0);
    main.cut_bottom(16.0);
    let chart = main;
    card(c, chart);
    let mut inner = chart.inset(16.0);
    let mut title = inner.cut_top(18.0);
    draw_label(
        c,
        f,
        title,
        "Requests per minute",
        STRONG,
        TEXT,
        Align::Left,
    );
    let live = title.cut_right(46.0);
    // A dot that breathes: the chart is live.
    let pulse = 0.55 + 0.45 * (t * 3.0).sin() as f32;
    c.fill_circle(pt(live.x + 5.0, live.cy()), 3.5, GREEN.fade(pulse));
    draw_label(
        c,
        f,
        rect(live.x + 14.0, live.y, 32.0, live.h),
        "Live",
        SMALL,
        MUTED,
        Align::Left,
    );
    inner.cut_top(12.0);
    let plot = inner;
    for i in 0..4 {
        let y = (plot.y + plot.h * i as f32 / 3.0).round();
        c.fill_rect(rect(plot.x, y, plot.w, 1.0), LINE.with_alpha(0.7));
    }
    // The series drifts steadily to the left, new values arriving on the
    // right: a sum of slow waves, so it never repeats visibly.
    let value = |x: f64| {
        let s = x + t * 0.35;
        0.52 + 0.22 * (s * 0.9).sin() + 0.13 * (s * 2.3 + 1.0).sin() + 0.07 * (s * 5.1 + 2.0).sin()
    };
    let points: Vec<(f32, f32)> = (0..=96)
        .map(|i| {
            let u = i as f32 / 96.0;
            let v = value(u as f64 * 7.0) as f32;
            (
                plot.x + u * plot.w,
                plot.bottom() - v.clamp(0.04, 0.96) * plot.h,
            )
        })
        .collect();
    let mut area = PathBuilder::new();
    let mut line = PathBuilder::new();
    area.move_to(plot.x, plot.bottom());
    for (i, (x, y)) in points.iter().enumerate() {
        area.line_to(*x, *y);
        if i == 0 {
            line.move_to(*x, *y);
        } else {
            line.line_to(*x, *y);
        }
    }
    area.line_to(plot.right(), plot.bottom());
    area.close();
    if let Some(path) = area.finish() {
        c.fill_path(&path, BLUE.with_alpha(0.10));
    }
    if let Some(path) = line.finish() {
        c.stroke_path(&path, 2.0, BLUE);
    }
    if let Some((x, y)) = points.last() {
        c.fill_circle(pt(*x - 1.0, *y), 5.0, CARD);
        c.fill_circle(pt(*x - 1.0, *y), 3.5, BLUE);
    }

    // --- The thing to blur ----------------------------------------------------
    card(c, key_card);
    let mut inner = key_card.inset(16.0);
    let copy = inner.cut_right(72.0).vcenter(30.0);
    c.fill_rrect(copy, 8.0, BG);
    c.stroke_rrect(copy, 8.0, 1.0, LINE);
    draw_label(c, f, copy, "Copy", LABEL, TEXT, Align::Center);
    draw_label(
        c,
        f,
        inner.cut_top(16.0),
        "API key",
        LABEL,
        MUTED,
        Align::Left,
    );
    inner.cut_top(6.0);
    let field = inner.cut_top(24.0);
    let key_w = draw_label(
        c,
        f,
        field,
        "demo_live_7Qm2x9LrT4vB8nKdW3sY",
        CODE,
        TEXT,
        Align::Left,
    );
    draw_label(
        c,
        f,
        rect(field.x + key_w + 12.0, field.y, 200.0, field.h),
        "created 3 days ago",
        BODY,
        FAINT,
        Align::Left,
    );
}

impl Driver for Scene {
    fn frame(&mut self, _id: SurfaceId, frame: &mut Frame) {
        draw(
            &mut frame.canvas,
            &mut self.fonts,
            frame.size,
            frame.input.time,
        );
        // Always animating.
        frame.out.repaint_in = Some(0.0);
        frame.out.start_move = frame.input.pressed & BTN_LEFT != 0;
    }

    fn paint_layer(
        &mut self,
        _id: SurfaceId,
        _layer: u32,
        _canvas: &mut Canvas,
        _size: (f32, f32),
    ) {
    }
}

fn main() {
    let (mut wl, mut event_loop) = Wl::connect().expect("a Wayland session is required");
    wl.create_window(WindowOptions {
        title: "Console",
        size: SIZE,
        margin: MARGIN,
    });
    let mut scene = Scene {
        fonts: Fonts::new(),
    };
    loop {
        if event_loop.dispatch(wl.timeout(), &mut wl).is_err() {
            break;
        }
        if wl
            .events
            .drain(..)
            .any(|(_, event)| matches!(event, Event::CloseRequested))
        {
            break;
        }
        wl.pump(&mut scene);
    }
}
