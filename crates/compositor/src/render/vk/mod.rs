// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The Vulkan backend of the renderer: the element renderer, framebuffer, renderbuffer and texture, and the blur
// (`blur`), on hyperwm-vulkan. Its renderer type is `RendererType::Vk` (docs/PICTURE.md).
//
// Owners (fleet Picture and tools; docs/PICTURE.md): render-vulkan
// (`vk_element_renderer`, `vk_framebuffer`, `vk_renderbuffer`, `vk_texture`),
// shaders (`shader_layouts`), blur (`blur`).

pub mod blur;
pub mod shader_layouts;
pub mod vk_element_renderer;
pub mod vk_framebuffer;
pub mod vk_renderbuffer;
pub mod vk_texture;
