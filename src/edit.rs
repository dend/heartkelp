//! What the user has done to a recording, as plain data.
//!
//! The editor mutates an [`Edit`]; the compositor (`compose.rs`) turns an
//! edit plus a source frame into pixels, for the preview and for export
//! alike. Nothing here touches pixels.

use serde::{Deserialize, Serialize};

/// A rectangle in source (captured) pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct PxRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl PxRect {
    pub const fn new(x: u32, y: u32, w: u32, h: u32) -> PxRect {
        PxRect { x, y, w, h }
    }

    pub fn right(&self) -> u32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> u32 {
        self.y + self.h
    }

    /// The part of `self` inside `other`, if any.
    pub fn intersect(&self, other: &PxRect) -> Option<PxRect> {
        let x0 = self.x.max(other.x);
        let y0 = self.y.max(other.y);
        let x1 = self.right().min(other.right());
        let y1 = self.bottom().min(other.bottom());
        (x1 > x0 && y1 > y0).then(|| PxRect::new(x0, y0, x1 - x0, y1 - y0))
    }
}

/// How an area is hidden.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZoneStyle {
    /// Heavy, smooth blur. Built from block averages, so the original
    /// detail is gone rather than merely softened.
    #[default]
    Blur,
    Pixelate,
    /// An opaque block.
    Solid,
}

impl ZoneStyle {
    pub const ALL: [ZoneStyle; 3] = [ZoneStyle::Blur, ZoneStyle::Pixelate, ZoneStyle::Solid];

    pub fn label(self) -> &'static str {
        match self {
            ZoneStyle::Blur => "Blur",
            ZoneStyle::Pixelate => "Pixelate",
            ZoneStyle::Solid => "Solid",
        }
    }
}

/// An area hidden for the whole recording.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Zone {
    pub rect: PxRect,
    pub style: ZoneStyle,
}

/// Shape of the finished picture when a background is in use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Aspect {
    /// Follow the recording.
    #[default]
    Auto,
    /// 16:9
    Wide,
    /// 4:3
    Classic,
    /// 1:1
    Square,
    /// 9:16
    Tall,
}

impl Aspect {
    pub const ALL: [Aspect; 5] = [
        Aspect::Auto,
        Aspect::Wide,
        Aspect::Classic,
        Aspect::Square,
        Aspect::Tall,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Aspect::Auto => "Auto",
            Aspect::Wide => "16:9",
            Aspect::Classic => "4:3",
            Aspect::Square => "1:1",
            Aspect::Tall => "9:16",
        }
    }

    /// Width over height, or `None` to follow the content.
    pub fn ratio(self) -> Option<f64> {
        match self {
            Aspect::Auto => None,
            Aspect::Wide => Some(16.0 / 9.0),
            Aspect::Classic => Some(4.0 / 3.0),
            Aspect::Square => Some(1.0),
            Aspect::Tall => Some(9.0 / 16.0),
        }
    }
}

/// The frame around the recording: background, breathing room, rounded
/// corners and shadow. With `background == 0` there is no frame at all and
/// the output is just the recording.
///
/// `padding`, `radius` and `shadow` are slider positions in `0..=1`; the
/// compositor decides what they mean in pixels.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FrameStyle {
    /// Index into `backgrounds::CATALOG`, plus one; `0` is "none". Saved
    /// by name, so settings survive the catalog being reordered or grown.
    #[serde(with = "background_name")]
    pub background: u8,
    pub padding: f32,
    pub radius: f32,
    pub shadow: f32,
    pub aspect: Aspect,
}

impl Default for FrameStyle {
    fn default() -> Self {
        FrameStyle {
            background: 0,
            padding: 0.45,
            radius: 0.4,
            shadow: 0.6,
            aspect: Aspect::Auto,
        }
    }
}

impl FrameStyle {
    pub fn is_plain(&self) -> bool {
        self.background == 0
    }

    pub fn sanitize(&mut self) {
        let fallback = FrameStyle::default();
        // `clamp` passes NaN through, and a hand-edited file can hold one.
        let unit = |v: f32, d: f32| if v.is_finite() { v.clamp(0.0, 1.0) } else { d };
        self.padding = unit(self.padding, fallback.padding);
        self.radius = unit(self.radius, fallback.radius);
        self.shadow = unit(self.shadow, fallback.shadow);
        if self.background as usize > crate::backgrounds::CATALOG.len() {
            self.background = 0;
        }
    }
}

/// (De)serialise a background id as its catalog name.
mod background_name {
    use serde::{Deserialize, Deserializer, Serializer};

    use crate::backgrounds::CATALOG;

    pub fn serialize<S: Serializer>(id: &u8, s: S) -> Result<S::Ok, S::Error> {
        let name = (*id as usize)
            .checked_sub(1)
            .and_then(|i| CATALOG.get(i))
            .map_or("none", |b| b.name);
        s.serialize_str(&name.to_lowercase())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
        // Anything unrecognised (a name from a newer version, a number
        // from an older one) means "none" rather than a refusal to start.
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Any {
            Name(String),
            #[allow(dead_code)]
            Other(serde::de::IgnoredAny),
        }
        Ok(match Any::deserialize(d)? {
            Any::Name(name) => CATALOG
                .iter()
                .position(|b| b.name.eq_ignore_ascii_case(&name))
                .map_or(0, |i| i as u8 + 1),
            Any::Other(_) => 0,
        })
    }
}

// Hash by bit pattern so an edit can key caches.
impl std::hash::Hash for FrameStyle {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.background.hash(state);
        self.padding.to_bits().hash(state);
        self.radius.to_bits().hash(state);
        self.shadow.to_bits().hash(state);
        self.aspect.hash(state);
    }
}

/// Everything that turns the raw recording into the finished one.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    /// Range kept, in seconds on the clip's timeline.
    pub trim: (f64, f64),
    pub crop: Option<PxRect>,
    pub zones: Vec<Zone>,
    pub frame: FrameStyle,
}

impl Edit {
    pub fn new(duration: f64, frame: FrameStyle) -> Edit {
        Edit {
            trim: (0.0, duration),
            crop: None,
            zones: Vec::new(),
            frame,
        }
    }

    /// The part of the source that is shown: the crop, or everything.
    pub fn visible(&self, source: (u32, u32)) -> PxRect {
        let full = PxRect::new(0, 0, source.0, source.1);
        self.crop.and_then(|c| c.intersect(&full)).unwrap_or(full)
    }

    /// A value that changes whenever the *picture* would (trim excluded).
    pub fn picture_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.crop.hash(&mut h);
        self.zones.hash(&mut h);
        self.frame.hash(&mut h);
        h.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_area_is_the_crop_clamped_to_the_source() {
        let mut e = Edit::new(1.0, FrameStyle::default());
        assert_eq!(e.visible((800, 600)), PxRect::new(0, 0, 800, 600));
        e.crop = Some(PxRect::new(700, 500, 400, 400));
        assert_eq!(e.visible((800, 600)), PxRect::new(700, 500, 100, 100));
        e.crop = Some(PxRect::new(900, 0, 10, 10));
        assert_eq!(e.visible((800, 600)), PxRect::new(0, 0, 800, 600));
    }

    #[test]
    fn backgrounds_are_saved_by_name() {
        #[derive(Serialize, Deserialize)]
        struct Wrap {
            frame: FrameStyle,
        }
        let id = crate::backgrounds::CATALOG
            .iter()
            .position(|b| b.name == "Dusk")
            .unwrap() as u8
            + 1;
        let text = toml::to_string(&Wrap {
            frame: FrameStyle {
                background: id,
                ..FrameStyle::default()
            },
        })
        .unwrap();
        assert!(text.contains("background = \"dusk\""), "{text}");
        let back: Wrap = toml::from_str(&text).unwrap();
        assert_eq!(back.frame.background, id);
        // Unknown names and stray types are "none", not errors.
        for value in ["\"nebula\"", "7", "true"] {
            let w: Wrap = toml::from_str(&format!("[frame]\nbackground = {value}\n")).unwrap();
            assert_eq!(w.frame.background, 0, "{value}");
        }
        let none = toml::to_string(&Wrap {
            frame: FrameStyle::default(),
        })
        .unwrap();
        assert!(none.contains("background = \"none\""), "{none}");
    }

    #[test]
    fn nan_sliders_fall_back_to_defaults() {
        let mut f = FrameStyle {
            padding: f32::NAN,
            radius: f32::INFINITY,
            shadow: 3.0,
            ..FrameStyle::default()
        };
        f.sanitize();
        assert_eq!(f.padding, FrameStyle::default().padding);
        assert_eq!(f.radius, FrameStyle::default().radius);
        assert_eq!(f.shadow, 1.0);
    }

    #[test]
    fn picture_key_ignores_trim_but_not_the_picture() {
        let mut a = Edit::new(5.0, FrameStyle::default());
        let key = a.picture_key();
        a.trim = (1.0, 2.0);
        assert_eq!(a.picture_key(), key);
        a.zones.push(Zone {
            rect: PxRect::new(1, 2, 3, 4),
            style: ZoneStyle::Blur,
        });
        assert_ne!(a.picture_key(), key);
    }
}
