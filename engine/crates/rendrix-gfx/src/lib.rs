//! Rendrix graphics: the display list, text shaping, the wgpu renderer, and Canvas 2D raster state.

pub mod canvas;
pub mod canvas_gpu;
mod canvas_region;
pub mod context;
pub mod display;
pub mod effects;
pub mod gltf;
pub mod renderer;
pub mod scene3d;
pub mod svg;
pub mod text;
pub mod webfont;

pub use context::GpuContext;
pub use display::*;
pub use renderer::Renderer;
pub use scene3d::SceneStore;
pub mod canvas_scene;
pub use text::TextSystem;
