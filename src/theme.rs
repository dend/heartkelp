//! Design tokens: the single source of truth for colour, type, spacing and
//! shape. UI code refers to these names and never to raw numbers, which is
//! what keeps every surface of the app visually consistent.
//!
//! The system in one paragraph: a cool-neutral dark palette, one brand
//! accent (kelp green) for selection and confirmation, red reserved for
//! "recording" and nothing else, a five-step type ramp in Inter, a 4 px
//! spacing grid, and three control heights.

use crate::gfx::Color;
use crate::gfx::text::{TextStyle, Weight};

// --- Colour -----------------------------------------------------------------

/// Neutral ramp, darkest to lightest. Slightly cool so the green accent and
/// the red record colour both sit comfortably on it.
pub mod neutral {
    use crate::gfx::Color;
    /// Wells: the preview backdrop, the timeline track.
    pub const N950: Color = Color::hex(0x0F1012);
    pub const N900: Color = Color::hex(0x15161A);
    /// Window background.
    pub const N850: Color = Color::hex(0x1B1C20);
    /// Resting controls.
    pub const N800: Color = Color::hex(0x24262B);
    /// Hovered controls.
    pub const N750: Color = Color::hex(0x2D2F35);
    /// Pressed controls, selected segments.
    pub const N700: Color = Color::hex(0x383A42);
    pub const N600: Color = Color::hex(0x4A4D56);
    /// Disabled text and glyphs.
    pub const N500: Color = Color::hex(0x666A75);
    /// Tertiary text: hints, units, ruler labels.
    pub const N400: Color = Color::hex(0x8A8F9B);
    /// Secondary text.
    pub const N300: Color = Color::hex(0xADB1BC);
    pub const N200: Color = Color::hex(0xCDD0D8);
    /// Primary text.
    pub const N100: Color = Color::hex(0xECEEF2);
    pub const N50: Color = Color::hex(0xF7F8FA);
}

pub const BG: Color = neutral::N850;
pub const BG_WELL: Color = neutral::N950;
pub const CONTROL: Color = neutral::N800;
pub const CONTROL_HOVER: Color = neutral::N750;
pub const CONTROL_PRESSED: Color = neutral::N700;

pub const TEXT: Color = neutral::N100;
pub const TEXT_SECONDARY: Color = neutral::N300;
pub const TEXT_TERTIARY: Color = neutral::N400;
pub const TEXT_DISABLED: Color = neutral::N500;

/// Hairlines drawn over dark surfaces (window edge, dividers).
pub const HAIRLINE: Color = Color::rgba(255, 255, 255, 20);
pub const HAIRLINE_STRONG: Color = Color::rgba(255, 255, 255, 34);

/// Brand accent: selection, focus, confirmation, the trimmed range.
pub const ACCENT: Color = Color::hex(0x3DD68C);
pub const ACCENT_HOVER: Color = Color::hex(0x5BE0A2);
pub const ACCENT_PRESSED: Color = Color::hex(0x2FBE79);
/// Text and glyphs placed on an accent fill.
pub const ON_ACCENT: Color = Color::hex(0x052B19);
/// Tinted backdrop for accent-coloured content on a dark surface.
pub const ACCENT_SUBTLE: Color = Color::rgba(61, 214, 140, 36);

/// Recording. Used for the record button, the live indicator and the
/// outline of a region being captured — never for generic destructive UI.
pub const RECORD: Color = Color::hex(0xFF5247);
pub const RECORD_HOVER: Color = Color::hex(0xFF6E64);
pub const RECORD_PRESSED: Color = Color::hex(0xE5433A);
pub const ON_RECORD: Color = Color::hex(0xFFFFFF);

pub const WARNING: Color = Color::hex(0xF5B83D);
pub const DANGER_TEXT: Color = Color::hex(0xFF8A80);

/// Scrim over the desktop while picking a region.
pub const SCRIM: Color = Color::rgba(0, 0, 0, 122);

// --- Type ramp --------------------------------------------------------------
// Five sizes. Numerals that tick or line up use the `_NUM` variants, which
// switch on tabular figures so digits never jitter.

/// 11 px — ruler ticks, field labels, units.
pub const CAPTION: TextStyle = TextStyle::new(11.0, Weight::Medium);
pub const CAPTION_NUM: TextStyle = CAPTION.tabular();
/// 12 px — secondary controls, chips, hints.
pub const LABEL: TextStyle = TextStyle::new(12.0, Weight::Medium);
pub const LABEL_NUM: TextStyle = LABEL.tabular();
/// 13 px — the default for everything else.
pub const BODY: TextStyle = TextStyle::new(13.0, Weight::Regular);
pub const BODY_STRONG: TextStyle = TextStyle::new(13.0, Weight::Semibold);
pub const BODY_NUM: TextStyle = TextStyle::new(13.0, Weight::Medium).tabular();
/// 15 px — window and section titles.
pub const TITLE: TextStyle = TextStyle::new(15.0, Weight::Semibold);
/// 22 px — the one large readout per screen.
pub const DISPLAY_NUM: TextStyle = TextStyle::new(22.0, Weight::Semibold).tabular();
/// Countdown numerals.
pub const COUNTDOWN: TextStyle = TextStyle::new(88.0, Weight::Semibold).tabular();

// --- Space ------------------------------------------------------------------
// A 4 px grid. Name the step, not the number.

pub const S1: f32 = 4.0;
pub const S2: f32 = 8.0;
pub const S3: f32 = 12.0;
pub const S4: f32 = 16.0;
pub const S5: f32 = 20.0;
pub const S6: f32 = 24.0;
pub const S8: f32 = 32.0;

// --- Shape ------------------------------------------------------------------

/// Small insets: segments inside a segmented control, tags.
pub const R_SM: f32 = 6.0;
/// Controls.
pub const R_MD: f32 = 8.0;
/// Cards, wells, the preview.
pub const R_LG: f32 = 10.0;
/// Windows and floating panels.
pub const R_WINDOW: f32 = 14.0;

/// Control heights.
pub const H_SM: f32 = 28.0;
pub const H_MD: f32 = 32.0;
pub const H_LG: f32 = 36.0;

pub const ICON: f32 = 16.0;

// --- Elevation --------------------------------------------------------------

/// Transparent margin every floating surface keeps around its panel so the
/// shadow has room to fall off.
pub const SHADOW_MARGIN: f32 = 32.0;

pub struct Shadow {
    pub blur: f32,
    pub dy: f32,
    pub color: Color,
}

/// Two stacked shadows read as real depth: a wide soft one for ambience and
/// a tight one that grounds the edge.
pub const SHADOW_AMBIENT: Shadow = Shadow {
    blur: 28.0,
    dy: 10.0,
    color: Color::rgba(0, 0, 0, 96),
};
pub const SHADOW_KEY: Shadow = Shadow {
    blur: 6.0,
    dy: 2.0,
    color: Color::rgba(0, 0, 0, 80),
};

// --- Motion -----------------------------------------------------------------

/// Hover and press feedback.
pub const T_FAST: f32 = 0.09;
/// State changes: selection moving, panels appearing.
pub const T_BASE: f32 = 0.18;
/// Layout changes: a window growing.
pub const T_SLOW: f32 = 0.26;
