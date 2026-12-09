//! Translation of the original engine's shader dialect (old GLSL + HLSL helpers) to Vulkan GLSL 450,
//! checked and converted by naga for wgpu.

pub mod cache;
pub mod preprocess;
pub mod translate;
pub mod uniforms;

pub use translate::{compile, Program, Stage};
