//! Offscreen rendering of wallpapers. First stage: image layers only (no effects, particles,
//! puppets, text or scripts yet), drawn on the GPU into a PNG.

pub mod assets;
pub mod diagnostics;
mod timing;
pub mod gpu;
pub mod layers;
pub mod material;
pub mod particles;
pub mod puppet;
pub mod scene3d;
pub mod still;
pub mod text;
pub mod video;
mod web;
pub mod yuv;

pub use assets::Assets;
pub use gpu::{Gpu, Renderer, gpu_or_skip, we_assets_or_skip};
pub use layers::{Cache, Layers};
