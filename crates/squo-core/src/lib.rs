#![doc = include_str!("../README.md")]

mod capabilities;
mod format;
mod inspection;
mod jpeg_metadata;
mod preview;
mod processing;
mod raster_decode;
mod resize;
#[cfg(windows)]
mod wic;

pub use capabilities::*;
pub use format::{detect_path_kind, validate_bytes, validate_output_bytes, ImageKind};
pub use inspection::raster_reencode_may_discard_data;
pub use preview::render_preview_png;
pub use processing::*;
pub use resize::{ResizeMode, TransformOptions};
