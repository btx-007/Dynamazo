//! Exposure series → one scene image.
//!
//! * [`series`]: opens the photos, works out their exposures, sorts them and collects warnings.
//! * [`align`]: finds shift and rotation between two photos of different brightness.
//! * [`refine`]: improves that below one pixel, including tilt; [`warp`] moves the photo.
//! * [`response`]: measures the tone curve of developed photos.
//! * [`ghost`]: finds things that moved.
//! * [`merge`]: combines the photos into linear scene light (1.0 = white of the reference photo).

pub mod align;
pub mod ghost;
pub mod merge;
pub mod refine;
pub mod response;
pub mod series;
pub mod settings;
pub mod warp;

use azo_core::image::ImageF32;

/// One developed photo of a series.
pub struct Frame {
    /// Linear sRGB as the photo recorded it (not divided by its exposure).
    pub image: ImageF32,
    /// Closeness to clipping per pixel, 0..255.
    pub level: Vec<u8>,
    /// True for camera RAW (no tone curve, clean dark values).
    pub raw: bool,
}

pub use merge::{merge_frames, Merged};
pub use series::{Series, Shot};
pub use settings::MergeOptions;
pub use warp::Transform;
