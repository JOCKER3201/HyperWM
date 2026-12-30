// The module tree of the renderer. Owners per file: docs/PICTURE.md (fleet
// Picture and tools).

pub mod async_resource_gatherer;
pub mod blur;
pub mod context;
pub mod decorations;
pub mod element_renderer;
pub mod framebuffer;
pub mod pass;
pub mod renderbuffer;
pub mod renderer;
pub mod renderer_assets;
pub mod scene;
pub mod scene_resources;
pub mod screen_shader;
pub mod shader;
pub mod shader_loader;
pub mod surface_buffer_use;
pub mod sync_fd_manager;
pub mod text_engine;
pub mod texture;
pub mod transformer;
pub mod types;
pub mod vk;
pub mod vk_renderer;
pub mod vulkan;
pub mod window_render_presentation;
