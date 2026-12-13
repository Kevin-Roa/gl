//! Dithered game art.
//!
//! Every art source (generated or a real image) produces a [`LevelGrid`]:
//! a coarse grid of levels 0..=4 where 0 is the page background and 1..=4 index a
//! four-colour [`Palette`]. One renderer turns grids into RGBA, so the look is shared.

mod bayer;
mod generate;
mod grid;
mod image_src;
mod mask;
mod palette;

pub use bayer::{BAYER, Dither, Quant, quantize, quantize_opt};
pub use generate::{GenParams, Generator};
pub use grid::{LevelGrid, dissolve_rgba, smooth_lut};
pub use image_src::{
    Chroma, PlaceOpts, Placement, color_placed, dominant_hue, quantize_luma, quantize_luma_mode,
    quantize_luma_opt, quantize_placed,
};
pub use mask::Mask;
pub use palette::{Palette, Rgb};
