//! Icon set, drawn as vectors.
//!
//! Every icon lives on a 16x16 grid and is described with SVG path syntax
//! (the M/L/H/V/C/Q/Z subset, absolute or relative). Stroked shapes use a
//! 1.5 px round-capped line; coordinates sit on half units so that at the
//! native 16 px size each stroke covers one full device pixel with a soft
//! quarter-pixel edge either side.

use std::cell::RefCell;
use std::collections::HashMap;

use tiny_skia::{Path, PathBuilder};

use super::canvas::{Canvas, Color};
use super::geom::{Rect, pt};

pub const ICON_GRID: f32 = 16.0;
pub const ICON_STROKE: f32 = 1.5;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Screen,
    Region,
    Record,
    Stop,
    Play,
    Pause,
    Settings,
    Close,
    Check,
    ChevronDown,
    Back,
    Folder,
    Copy,
    Trash,
    Pointer,
    Timer,
    Save,
    Plus,
    Reset,
    Grip,
    Alert,
    Undo,
    Redo,
    /// Open with another application.
    External,
    /// "No background": an empty chip with a slash.
    Slash,
}

enum Shape {
    /// Open or closed outline.
    Stroke(&'static str),
    /// Solid area.
    Fill(&'static str),
    StrokeCircle(f32, f32, f32),
    FillCircle(f32, f32, f32),
    /// x, y, w, h, radius
    FillRRect(f32, f32, f32, f32, f32),
    StrokeRRect(f32, f32, f32, f32, f32),
}

fn shapes(icon: Icon) -> &'static [Shape] {
    use Shape::*;
    match icon {
        // A display on a short stand.
        Icon::Screen => &[
            StrokeRRect(1.5, 2.5, 13.0, 9.0, 2.0),
            Stroke("M5.5 14.5 H10.5 M8 11.5 V14.5"),
        ],
        // Four corner brackets: a selection marquee.
        Icon::Region => &[Stroke(
            "M1.5 5.5 V3.5 Q1.5 1.5 3.5 1.5 H5.5 \
             M10.5 1.5 H12.5 Q14.5 1.5 14.5 3.5 V5.5 \
             M14.5 10.5 V12.5 Q14.5 14.5 12.5 14.5 H10.5 \
             M5.5 14.5 H3.5 Q1.5 14.5 1.5 12.5 V10.5",
        )],
        Icon::Record => &[FillCircle(8.0, 8.0, 4.5)],
        Icon::Stop => &[FillRRect(3.5, 3.5, 9.0, 9.0, 2.0)],
        // Nudged right of centre: a triangle's visual mass sits left.
        Icon::Play => &[Fill(
            "M5.2 3.3 Q5.2 2.2 6.2 2.8 L13.1 7.1 Q14 8 13.1 8.9 L6.2 13.2 Q5.2 13.8 5.2 12.7 Z",
        )],
        Icon::Pause => &[
            FillRRect(3.5, 3.0, 3.25, 10.0, 1.0),
            FillRRect(9.25, 3.0, 3.25, 10.0, 1.0),
        ],
        // Two sliders with knobs.
        Icon::Settings => &[
            Stroke("M1.5 4.5 H7.5 M12.5 4.5 H14.5 M1.5 11.5 H3.5 M8.5 11.5 H14.5"),
            StrokeCircle(10.0, 4.5, 2.0),
            StrokeCircle(6.0, 11.5, 2.0),
        ],
        Icon::Close => &[Stroke("M4 4 L12 12 M12 4 L4 12")],
        Icon::Check => &[Stroke("M3 8.5 L6.5 12 L13 4.5")],
        Icon::ChevronDown => &[Stroke("M4 6.25 L8 10.25 L12 6.25")],
        Icon::Back => &[Stroke("M9.75 3.5 L5.25 8 L9.75 12.5")],
        Icon::Folder => &[Stroke(
            "M1.5 12 V4 Q1.5 2.5 3 2.5 H5.6 Q6.3 2.5 6.8 3.1 L7.7 4.5 H13 Q14.5 4.5 14.5 6 \
             V12 Q14.5 13.5 13 13.5 H3 Q1.5 13.5 1.5 12 Z",
        )],
        Icon::Copy => &[
            StrokeRRect(5.5, 5.5, 9.0, 9.0, 2.0),
            Stroke("M3 10.5 Q1.5 10.5 1.5 9 V3.5 Q1.5 1.5 3.5 1.5 H9 Q10.5 1.5 10.5 3"),
        ],
        Icon::Trash => &[Stroke(
            "M2.5 4.5 H13.5 M6 4.5 V3 Q6 1.5 7.5 1.5 H8.5 Q10 1.5 10 3 V4.5 \
             M3.9 4.5 L4.5 12.6 Q4.6 14.5 6.4 14.5 H9.6 Q11.4 14.5 11.5 12.6 L12.1 4.5 \
             M6.6 7.5 V11.5 M9.4 7.5 V11.5",
        )],
        Icon::Pointer => &[Stroke(
            "M3.5 2 L3.5 12.6 L6.4 10 L8.4 14.2 L10.4 13.3 L8.4 9.2 L12.3 9 Z",
        )],
        Icon::Timer => &[
            StrokeCircle(8.0, 9.0, 5.5),
            Stroke("M6 1.5 H10 M8 9 V6 M12.5 4 L13.5 3"),
        ],
        Icon::Save => &[Stroke(
            "M8 2 V10.5 M4.5 7 L8 10.5 L11.5 7 M2.5 12 V13 Q2.5 14.5 4 14.5 H12 Q13.5 14.5 13.5 13 V12",
        )],
        Icon::Plus => &[Stroke("M8 3 V13 M3 8 H13")],
        // Counter-clockwise arrow.
        Icon::Reset => &[Stroke(
            "M2.5 3 V6.5 H6 M2.9 6.3 Q4.6 2.5 8.3 2.5 Q13.5 2.9 13.5 8 Q13.2 13.4 8 13.5 Q4.3 13.4 2.9 10.2",
        )],
        Icon::Grip => &[
            FillCircle(6.0, 4.0, 1.0),
            FillCircle(10.0, 4.0, 1.0),
            FillCircle(6.0, 8.0, 1.0),
            FillCircle(10.0, 8.0, 1.0),
            FillCircle(6.0, 12.0, 1.0),
            FillCircle(10.0, 12.0, 1.0),
        ],
        Icon::Alert => &[
            Stroke("M8 2 L14.5 13.5 H1.5 Z M8 6.5 V9.5"),
            FillCircle(8.0, 11.6, 0.9),
        ],
        // A line that turns back on itself, with an arrowhead.
        Icon::Undo => &[Stroke(
            "M5.5 3 L2.5 6 L5.5 9 M2.5 6 H9.5 Q13.5 6 13.5 9.75 Q13.5 13.5 9.5 13.5 H6",
        )],
        Icon::Redo => &[Stroke(
            "M10.5 3 L13.5 6 L10.5 9 M13.5 6 H6.5 Q2.5 6 2.5 9.75 Q2.5 13.5 6.5 13.5 H10",
        )],
        // An arrow leaving a box.
        Icon::External => &[Stroke(
            "M9.5 2.5 H13.5 V6.5 M13.5 2.5 L7.5 8.5 \
             M6.5 3.5 H4.5 Q2.5 3.5 2.5 5.5 V11.5 Q2.5 13.5 4.5 13.5 H10.5 Q12.5 13.5 12.5 11.5 V9.5",
        )],
        Icon::Slash => &[Stroke("M3.5 12.5 L12.5 3.5")],
    }
}

struct Built {
    stroke: Option<Path>,
    fill: Option<Path>,
}

thread_local! {
    static CACHE: RefCell<HashMap<Icon, Built>> = RefCell::new(HashMap::new());
}

fn build(icon: Icon) -> Built {
    let mut stroke = PathBuilder::new();
    let mut fill = PathBuilder::new();
    for shape in shapes(icon) {
        match *shape {
            Shape::Stroke(d) => parse_path(d, &mut stroke),
            Shape::Fill(d) => parse_path(d, &mut fill),
            Shape::StrokeCircle(x, y, r) => stroke.push_circle(x, y, r),
            Shape::FillCircle(x, y, r) => fill.push_circle(x, y, r),
            Shape::FillRRect(x, y, w, h, r) => push_rrect(&mut fill, x, y, w, h, r),
            Shape::StrokeRRect(x, y, w, h, r) => push_rrect(&mut stroke, x, y, w, h, r),
        }
    }
    Built {
        stroke: stroke.finish(),
        fill: fill.finish(),
    }
}

fn push_rrect(pb: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    if let Some(path) = super::canvas::rrect_path(Rect { x, y, w, h }, [r; 4]) {
        pb.push_path(&path);
    }
}

/// Draw `icon` centered in `bounds` at `size` logical pixels.
pub fn draw_icon(canvas: &mut Canvas, icon: Icon, bounds: Rect, size: f32, color: Color) {
    if canvas.is_null() {
        return;
    }
    let k = size / ICON_GRID;
    // Snap the grid origin to whole pixels so half-unit strokes stay crisp.
    let at = pt(
        (bounds.cx() - size / 2.0).round(),
        (bounds.cy() - size / 2.0).round(),
    );
    // Keep the stroke weight proportional but never hairline-thin.
    let width = (ICON_STROKE * k).max(1.25);
    CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        let built = cache.entry(icon).or_insert_with(|| build(icon));
        if let Some(path) = &built.fill {
            canvas.fill_path_scaled(path, at, k, color);
        }
        if let Some(path) = &built.stroke {
            canvas.stroke_path_scaled(path, at, k, width, color);
        }
    });
}

/// Minimal SVG path-data parser: M L H V C Q Z, absolute and relative.
fn parse_path(d: &str, pb: &mut PathBuilder) {
    let mut nums: Vec<f32> = Vec::with_capacity(8);
    let mut cmd = ' ';
    let (mut cx, mut cy) = (0.0f32, 0.0f32);
    let (mut sx, mut sy) = (0.0f32, 0.0f32);

    let mut flush = |cmd: char, nums: &mut Vec<f32>, pb: &mut PathBuilder| {
        let rel = cmd.is_ascii_lowercase();
        let arity = match cmd.to_ascii_uppercase() {
            'M' | 'L' => 2,
            'H' | 'V' => 1,
            'Q' => 4,
            'C' => 6,
            'Z' => {
                pb.close();
                cx = sx;
                cy = sy;
                nums.clear();
                return;
            }
            _ => {
                nums.clear();
                return;
            }
        };
        let mut first = true;
        for a in nums.chunks_exact(arity) {
            let (ox, oy) = if rel { (cx, cy) } else { (0.0, 0.0) };
            match cmd.to_ascii_uppercase() {
                'M' => {
                    let (x, y) = (a[0] + ox, a[1] + oy);
                    // Extra coordinate pairs after a moveto are linetos.
                    if first {
                        pb.move_to(x, y);
                        sx = x;
                        sy = y;
                    } else {
                        pb.line_to(x, y);
                    }
                    cx = x;
                    cy = y;
                }
                'L' => {
                    cx = a[0] + ox;
                    cy = a[1] + oy;
                    pb.line_to(cx, cy);
                }
                'H' => {
                    cx = a[0] + ox;
                    pb.line_to(cx, cy);
                }
                'V' => {
                    cy = a[0] + oy;
                    pb.line_to(cx, cy);
                }
                'Q' => {
                    pb.quad_to(a[0] + ox, a[1] + oy, a[2] + ox, a[3] + oy);
                    cx = a[2] + ox;
                    cy = a[3] + oy;
                }
                'C' => {
                    pb.cubic_to(
                        a[0] + ox,
                        a[1] + oy,
                        a[2] + ox,
                        a[3] + oy,
                        a[4] + ox,
                        a[5] + oy,
                    );
                    cx = a[4] + ox;
                    cy = a[5] + oy;
                }
                _ => {}
            }
            first = false;
        }
        nums.clear();
    };

    let mut tok = String::new();
    let push_num = |tok: &mut String, nums: &mut Vec<f32>| {
        if !tok.is_empty() {
            if let Ok(v) = tok.parse::<f32>() {
                nums.push(v);
            }
            tok.clear();
        }
    };
    for ch in d.chars() {
        if ch.is_ascii_alphabetic() {
            push_num(&mut tok, &mut nums);
            if cmd != ' ' {
                flush(cmd, &mut nums, pb);
            }
            cmd = ch;
            if ch.eq_ignore_ascii_case(&'z') {
                flush(cmd, &mut nums, pb);
                cmd = ' ';
            }
        } else if ch == '-' {
            push_num(&mut tok, &mut nums);
            tok.push(ch);
        } else if ch.is_ascii_digit() || ch == '.' {
            tok.push(ch);
        } else {
            push_num(&mut tok, &mut nums);
        }
    }
    push_num(&mut tok, &mut nums);
    if cmd != ' ' {
        flush(cmd, &mut nums, pb);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_builds_some_geometry() {
        for icon in [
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
        ] {
            let built = build(icon);
            assert!(
                built.stroke.is_some() || built.fill.is_some(),
                "{icon:?} is empty"
            );
            for path in [&built.stroke, &built.fill].into_iter().flatten() {
                let b = path.bounds();
                assert!(
                    b.left() >= 0.0
                        && b.top() >= 0.0
                        && b.right() <= ICON_GRID
                        && b.bottom() <= ICON_GRID,
                    "{icon:?} leaves the grid: {b:?}"
                );
            }
        }
    }

    #[test]
    fn parser_handles_relative_and_implicit_commands() {
        let mut pb = PathBuilder::new();
        parse_path("M1 1 l2 0 0 2 h-2 Z", &mut pb);
        let b = pb.finish().unwrap().bounds();
        assert_eq!(
            (b.left(), b.top(), b.right(), b.bottom()),
            (1.0, 1.0, 3.0, 3.0)
        );
    }
}
