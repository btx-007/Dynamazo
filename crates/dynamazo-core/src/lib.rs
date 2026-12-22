//! Dynamazo image engine: turns scene light of any brightness range into a picture.
//!
//! Builds as `no_std + alloc` with `--no-default-features`.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod lite;
pub mod local;
pub mod presets;
pub mod screen;
pub mod settings;
pub mod tone;

pub use settings::{Depth, Detail, Develop, Drama};
pub use tone::{
    develop, render, render_region, render_region_with, render_with, Layers, SceneStats, Source,
};
