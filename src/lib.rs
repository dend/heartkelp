//! Heartkelp: a Wayland screen-to-GIF recorder.
//!
//! The crate is a library plus a thin binary so that development tools
//! (the UI gallery, capture probes) and tests can use the same code the app
//! runs.

pub mod app;
pub mod backgrounds;
pub mod capture;
pub mod compose;
pub mod config;
pub mod desktop;
pub mod edit;
pub mod export;
pub mod gfx;
pub mod platform;
pub mod theme;
pub mod ui;

/// Whether `HEARTKELP_TRACE` is set: input events, stage changes and
/// actions are then logged to stderr.
pub fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("HEARTKELP_TRACE").is_some())
}

/// Log a line to stderr when tracing is enabled.
#[macro_export]
macro_rules! trace {
    ($($arg:tt)*) => {
        if $crate::tracing() {
            eprintln!("[heartkelp] {}", format_args!($($arg)*));
        }
    };
}
