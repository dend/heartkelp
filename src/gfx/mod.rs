//! CPU drawing: geometry, a canvas over BGRA pixels, text, icons and image
//! scaling. Nothing in here knows about Wayland or about the app.

pub mod canvas;
pub mod geom;
pub mod icons;
pub mod image;
pub mod text;

pub use canvas::{Canvas, Color};
pub use geom::{Point, Rect, pt, rect};
pub use icons::{Icon, draw_icon};
pub use text::{Elide, Fonts, TextLayout, TextStyle, Weight};
