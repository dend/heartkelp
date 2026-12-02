//! The idle toolbar: what to capture, the record button, and settings.

use crate::config::{COUNTDOWN_CHOICES, CaptureMode, FPS_CHOICES, display_path};
use crate::gfx::text::Elide;
use crate::gfx::{Icon, Rect, rect};
use crate::platform::{BTN_LEFT, Frame, Key, SurfaceId};
use crate::theme::{self, neutral};
use crate::ui::widgets::{ButtonKind, Segment};
use crate::ui::{Align, Memory, Ui, id};

use super::{Action, App, Stage};

pub const WIDTH: f32 = 496.0;
pub const HEIGHT: f32 = 48.0;
const PAD: f32 = theme::S2;
const ROW_H: f32 = 40.0;
const SHEET_H: f32 = theme::S2 + 4.0 * ROW_H + theme::S2;
const ERROR_H: f32 = 40.0;

pub struct Toolbar {
    pub id: SurfaceId,
    mem: Memory,
    settings_open: bool,
}

impl Toolbar {
    pub fn new(id: SurfaceId) -> Toolbar {
        Toolbar {
            id,
            mem: Memory::default(),
            settings_open: false,
        }
    }
}

pub(super) fn frame(app: &mut App, frame: &mut Frame) {
    let App {
        fonts,
        toolbar,
        cfg,
        actions,
        error,
        output,
        stage,
        ..
    } = app;
    let Some(Toolbar {
        mem, settings_open, ..
    }) = toolbar.as_mut()
    else {
        return;
    };
    let idle = *stage == Stage::Idle;
    let mut ui = Ui::new(frame, fonts, mem);

    // The window grows to reveal settings and messages.
    let sheet = ui.animate_bool(id("tb.sheet"), *settings_open, theme::T_SLOW);
    let alert = ui.animate_bool(id("tb.alert"), error.is_some(), theme::T_BASE);
    let want_h = (HEIGHT + sheet * SHEET_H + alert * ERROR_H).round();

    let panel = ui.bounds();
    ui.panel(panel, theme::R_WINDOW);

    // --- Main row ------------------------------------------------------------
    let mut row = rect(PAD, PAD, WIDTH - 2.0 * PAD, theme::H_MD);

    let seg = row.cut_left(176.0);
    let segments = [
        Segment {
            icon: Some(Icon::Screen),
            label: "Screen",
        },
        Segment {
            icon: Some(Icon::Region),
            label: "Region",
        },
    ];
    let selected = if cfg.mode == CaptureMode::Screen {
        0
    } else {
        1
    };
    if let Some(i) = ui.segmented(id("tb.mode"), seg, &segments, selected) {
        cfg.mode = if i == 0 {
            CaptureMode::Screen
        } else {
            CaptureMode::Region
        };
        // Choosing "Region" with nothing selected yet goes straight to
        // selecting one.
        if cfg.mode == CaptureMode::Region && cfg.region.is_none() {
            actions.push(Action::OpenSelector);
        }
    }
    row.cut_left(theme::S2);

    let close = row.cut_right(theme::H_MD);
    row.cut_right(2.0);
    let gear = row.cut_right(theme::H_MD);
    row.cut_right(theme::S2);
    let record = row.cut_right(100.0);
    row.cut_right(theme::S2);

    // What will be captured, in real pixels.
    let scale = output
        .as_ref()
        .map_or(1.0, |o| o.pixel_size.0 as f32 / o.size.0.max(1) as f32);
    match cfg.mode {
        CaptureMode::Screen => {
            if let Some(o) = output.as_ref() {
                let text = format!("{} × {}", o.pixel_size.0, o.pixel_size.1);
                ui.label(
                    row,
                    &text,
                    theme::LABEL_NUM,
                    theme::TEXT_TERTIARY,
                    Align::Left,
                );
            }
        }
        CaptureMode::Region => {
            let text = match cfg.region {
                Some([_, _, w, h]) => {
                    format!(
                        "{} × {}",
                        (w as f32 * scale).round() as i32,
                        (h as f32 * scale).round() as i32
                    )
                }
                None => "Select area".to_owned(),
            };
            let w = (ui.text_width(&text, theme::LABEL_NUM) + 2.0 * theme::S3)
                .round()
                .min(row.w);
            let chip = rect(row.x, row.y, w, row.h);
            let resp = ui.button(
                id("tb.region"),
                chip,
                ButtonKind::Secondary,
                None,
                &text,
                idle,
            );
            ui.tooltip(id("tb.region"), chip, resp.hovered, "Change the region");
            if resp.clicked {
                actions.push(Action::OpenSelector);
            }
        }
    }

    if ui
        .button(
            id("tb.record"),
            record,
            ButtonKind::Record,
            Some(Icon::Record),
            "Record",
            idle,
        )
        .clicked
    {
        actions.push(Action::StartRecording);
    }

    if *settings_open {
        ui.canvas
            .fill_rrect(gear, theme::R_MD, theme::CONTROL_PRESSED);
    }
    if ui
        .icon_button(
            id("tb.settings"),
            gear,
            Icon::Settings,
            if *settings_open { "" } else { "Settings" },
        )
        .clicked
    {
        *settings_open = !*settings_open;
    }
    if ui
        .icon_button(id("tb.close"), close, Icon::Close, "Quit")
        .clicked
    {
        actions.push(Action::Quit);
    }

    let mut y = HEIGHT;

    // --- Message row -----------------------------------------------------------
    if alert > 0.0 {
        if let Some(message) = error.clone() {
            let fade = alert;
            ui.canvas
                .fill_rect(rect(0.0, y, WIDTH, 1.0), theme::HAIRLINE);
            let mut r = rect(theme::S4, y, WIDTH - theme::S4 - PAD, ERROR_H);
            let dismiss = r.cut_right(theme::H_MD).vcenter(theme::H_MD);
            let icon = r.cut_left(theme::ICON);
            ui.icon(Icon::Alert, icon, theme::WARNING.fade(fade));
            r.cut_left(theme::S2);
            ui.label(
                r,
                &message,
                theme::LABEL,
                theme::DANGER_TEXT.fade(fade),
                Align::Left,
            );
            if ui
                .icon_button(id("tb.dismiss"), dismiss, Icon::Close, "")
                .clicked
            {
                *error = None;
            }
        }
        y += alert * ERROR_H;
    }

    // --- Settings sheet -------------------------------------------------------
    if sheet > 0.0 {
        ui.canvas
            .fill_rect(rect(0.0, y.round(), WIDTH, 1.0), theme::HAIRLINE);
        // Rows are only interactive once fully revealed; while the sheet
        // slides they are simply clipped by the window edge.
        let mut r = rect(0.0, y.round() + theme::S2, WIDTH, 4.0 * ROW_H);

        let row_rect = |r: &mut Rect, ui: &mut Ui, label: &str| -> Rect {
            let mut row = r.cut_top(ROW_H);
            row.cut_left(theme::S4);
            row.cut_right(theme::S3);
            ui.label(row, label, theme::BODY, theme::TEXT_SECONDARY, Align::Left);
            row
        };

        let row = row_rect(&mut r, &mut ui, "Frames per second");
        let labels: Vec<String> = FPS_CHOICES.iter().map(|f| f.to_string()).collect();
        let items: Vec<Segment> = labels
            .iter()
            .map(|l| Segment {
                icon: None,
                label: l,
            })
            .collect();
        let control = rect(row.right() - 224.0, row.y, 224.0, row.h).vcenter(theme::H_SM);
        let current = FPS_CHOICES
            .iter()
            .position(|f| *f == cfg.fps)
            .unwrap_or(FPS_CHOICES.len() - 1);
        if let Some(i) = ui.segmented(id("tb.fps"), control, &items, current) {
            cfg.fps = FPS_CHOICES[i];
        }

        let row = row_rect(&mut r, &mut ui, "Countdown");
        let items = [
            Segment {
                icon: None,
                label: "Off",
            },
            Segment {
                icon: None,
                label: "3 s",
            },
            Segment {
                icon: None,
                label: "5 s",
            },
        ];
        let control = rect(row.right() - 168.0, row.y, 168.0, row.h).vcenter(theme::H_SM);
        let current = COUNTDOWN_CHOICES
            .iter()
            .position(|c| *c == cfg.countdown)
            .unwrap_or(0);
        if let Some(i) = ui.segmented(id("tb.countdown"), control, &items, current) {
            cfg.countdown = COUNTDOWN_CHOICES[i];
        }

        let row = row_rect(&mut r, &mut ui, "Show pointer");
        if ui.toggle(
            id("tb.cursor"),
            rect(row.right() - 34.0, row.y, 34.0, row.h),
            cfg.show_cursor,
        ) {
            cfg.show_cursor = !cfg.show_cursor;
        }

        let mut row = row_rect(&mut r, &mut ui, "Save to");
        let choose = row.cut_right(84.0).vcenter(theme::H_SM);
        row.cut_right(theme::S3);
        let label_w = ui.text_width("Save to", theme::BODY) + theme::S4;
        let path_rect = rect(row.x + label_w, row.y, (row.w - label_w).max(0.0), row.h);
        let path = display_path(&cfg.output_dir);
        ui.label_elided(
            path_rect,
            &path,
            theme::LABEL,
            theme::TEXT,
            Align::Right,
            Elide::Start,
        );
        if ui
            .button(
                id("tb.choose"),
                choose,
                ButtonKind::Secondary,
                None,
                "Choose…",
                true,
            )
            .clicked
        {
            actions.push(Action::ChooseOutputDir);
        }
    }

    // --- Keyboard -----------------------------------------------------------------
    if idle && (ui.key(Key::Enter) || ui.key(Key::Space)) {
        actions.push(Action::StartRecording);
    }
    if ui.key(Key::Escape) && *settings_open {
        *settings_open = false;
    }
    if ui.ctrl_key(Key::Char('q')) || ui.ctrl_key(Key::Char('w')) {
        actions.push(Action::Quit);
    }

    ui.draw_tooltip(rect(-theme::S6, 0.0, WIDTH + 2.0 * theme::S6, want_h));

    // A press on bare panel drags the window.
    let start_move = ui.input.pressed & BTN_LEFT != 0 && !ui.press_consumed();
    let _ = neutral::N900;
    let (cursor, repaint) = ui.finish();
    frame.out.cursor = cursor;
    frame.out.repaint_in = repaint;
    frame.out.start_move = start_move;
    frame.out.resize = Some((WIDTH as u32, want_h as u32));
}
