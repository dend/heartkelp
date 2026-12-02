//! Persistent settings, stored as TOML in `~/.config/heartkelp/config.toml`.
//!
//! Every field has a default and unknown or malformed values fall back to
//! it, so an old or hand-edited file never prevents startup.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::edit::FrameStyle;
use crate::export::Format;

pub const FPS_CHOICES: [u32; 5] = [10, 15, 20, 24, 30];
pub const COUNTDOWN_CHOICES: [u32; 3] = [0, 3, 5];
/// Export size as a percentage of the composed size.
pub const SCALE_CHOICES: [u32; 3] = [100, 75, 50];
/// Export frame rates. Video is written at exactly this rate; GIF and WebP
/// treat it as a ceiling and skip frames that did not change.
pub const EXPORT_FPS_CHOICES: [u32; 5] = [10, 15, 20, 24, 30];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    #[default]
    Screen,
    Region,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// Best looking, largest, slowest to encode.
    High,
    #[default]
    Balanced,
    /// Smallest file.
    Small,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::High, Quality::Balanced, Quality::Small];

    pub fn label(self) -> &'static str {
        match self {
            Quality::High => "High",
            Quality::Balanced => "Balanced",
            Quality::Small => "Small",
        }
    }

    /// gifski quality (1..=100) and whether to use its fast mode.
    pub fn gifski(self) -> (u8, bool) {
        match self {
            Quality::High => (100, false),
            Quality::Balanced => (90, false),
            Quality::Small => (70, true),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Capture frame rate.
    #[serde(alias = "default_fps")]
    pub fps: u32,
    /// Seconds to count down before recording starts (0 = start at once).
    pub countdown: u32,
    pub show_cursor: bool,
    pub output_dir: PathBuf,
    pub mode: CaptureMode,
    /// Last selected region as `[x, y, width, height]` in logical pixels,
    /// relative to the top-left of the desktop's work area.
    pub region: Option<[i32; 4]>,
    pub export_scale: u32,
    pub quality: Quality,
    /// File type of the last export.
    pub format: Format,
    pub export_fps: u32,
    /// Lets the desktop portal skip its consent dialog on later runs.
    pub portal_restore_token: Option<String>,
    /// The look last given to the frame around a recording. (A table, so
    /// it stays the last field: TOML wants plain values first.)
    pub frame: FrameStyle,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            fps: 30,
            countdown: 0,
            show_cursor: true,
            output_dir: default_output_dir(),
            mode: CaptureMode::Screen,
            region: None,
            export_scale: 100,
            quality: Quality::Balanced,
            format: Format::Gif,
            export_fps: 30,
            portal_restore_token: None,
            frame: FrameStyle::default(),
        }
    }
}

fn default_output_dir() -> PathBuf {
    dirs::picture_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Config {
    fn path() -> Option<PathBuf> {
        dirs::config_dir().map(|d| d.join("heartkelp").join("config.toml"))
    }

    pub fn load() -> Config {
        let text = Self::path().and_then(|p| std::fs::read_to_string(p).ok());
        let mut config: Config = text
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default();
        config.sanitize();
        config
    }

    /// Clamp everything to a value the UI can represent.
    fn sanitize(&mut self) {
        self.fps = nearest(&FPS_CHOICES, self.fps);
        self.countdown = nearest(&COUNTDOWN_CHOICES, self.countdown);
        self.export_scale = nearest(&SCALE_CHOICES, self.export_scale);
        self.export_fps = nearest(&EXPORT_FPS_CHOICES, self.export_fps);
        self.frame.sanitize();
        if self.output_dir.as_os_str().is_empty() {
            self.output_dir = default_output_dir();
        }
        if let Some([_, _, w, h]) = self.region
            && (w < 8 || h < 8)
        {
            self.region = None;
        }
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no configuration directory")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Write-then-rename so a crash mid-save cannot truncate the file.
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, text).map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
    }
}

fn nearest(choices: &[u32], value: u32) -> u32 {
    *choices
        .iter()
        .min_by_key(|c| c.abs_diff(value))
        .unwrap_or(&value)
}

/// `~`-shortened form of a path for display.
pub fn display_path(path: &std::path::Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return if rest.as_os_str().is_empty() {
            "~".into()
        } else {
            format!("~/{}", rest.display())
        };
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_previous_file_format() {
        let old = "default_fps = 24\noutput_dir = \"/tmp/gifs\"\n";
        let mut c: Config = toml::from_str(old).unwrap();
        c.sanitize();
        assert_eq!(c.fps, 24);
        assert_eq!(c.output_dir, PathBuf::from("/tmp/gifs"));
        assert_eq!(c.mode, CaptureMode::Screen);
    }

    #[test]
    fn out_of_range_values_snap_to_a_choice() {
        let mut c = Config {
            fps: 500,
            countdown: 4,
            export_scale: 60,
            ..Config::default()
        };
        c.region = Some([10, 10, 2, 300]);
        c.sanitize();
        assert_eq!((c.fps, c.countdown, c.export_scale), (30, 3, 50));
        assert_eq!(c.region, None);
    }

    #[test]
    fn round_trips_through_toml() {
        let c = Config {
            mode: CaptureMode::Region,
            region: Some([1, 2, 300, 200]),
            quality: Quality::Small,
            format: Format::Webm,
            export_fps: 15,
            portal_restore_token: Some("token".into()),
            frame: FrameStyle {
                background: 3,
                padding: 0.25,
                aspect: crate::edit::Aspect::Square,
                ..FrameStyle::default()
            },
            ..Config::default()
        };
        let text = toml::to_string_pretty(&c).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(back, c, "{text}");
    }

    #[test]
    fn a_file_from_before_formats_and_frames_still_loads() {
        let old = "fps = 30\nexport_scale = 75\nquality = \"high\"\nmode = \"region\"\nregion = [713, 317, 1927, 1224]\n";
        let mut c: Config = toml::from_str(old).unwrap();
        c.sanitize();
        assert_eq!(c.format, Format::Gif);
        assert_eq!(c.export_fps, 30);
        assert_eq!(c.frame, FrameStyle::default());
        assert_eq!(c.quality, Quality::High);
    }

    #[test]
    fn a_damaged_frame_table_is_repaired() {
        let text = "[frame]\nbackground = \"gone\"\npadding = 7.5\nradius = -1.0\n";
        let mut c: Config = toml::from_str(text).unwrap();
        c.sanitize();
        assert_eq!(c.frame.background, 0);
        assert_eq!((c.frame.padding, c.frame.radius), (1.0, 0.0));
    }
}
