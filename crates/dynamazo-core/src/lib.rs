//! Dynamazo image engine: turns scene light of any brightness range into a picture.
//!
//! Builds as `no_std + alloc` with `--no-default-features`.

#![cfg_attr(not(feature = "std"), no_std)]

extern crate alloc;

pub mod tone;
