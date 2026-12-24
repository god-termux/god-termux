mod color_outline;
mod cosmic_text_system;
#[cfg(target_os = "android")]
pub mod external;
#[cfg(target_os = "android")]
pub mod own_driver;
mod wgpu_atlas;
mod wgpu_context;
mod wgpu_renderer;

pub use cosmic_text_system::*;
pub use wgpu;
pub use wgpu_atlas::*;
pub use wgpu_context::*;
#[cfg(all(
    not(target_family = "wasm"),
    any(test, feature = "bench-support", feature = "test-support")
))]
pub use wgpu_renderer::WgpuHeadlessRenderer;
pub use wgpu_renderer::{GpuContext, WgpuRenderer, WgpuSurfaceConfig, CONFIG, GPU_MEMORY, PROBE, SYNC_GPU, WATCH_GPU_MEMORY};
