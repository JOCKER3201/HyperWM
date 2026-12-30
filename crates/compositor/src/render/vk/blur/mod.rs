// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The blur providers and materials on the Vulkan backend.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md.
//
// One file per provider and material pair, drawing through
// `render::vulkan::VulkanImpl::draw_effect` with the modules of
// `render::shader_loader` and the blocks of `render::vk::shader_layouts`.

pub mod acrylic;
pub mod aurora;
pub mod blur_animation_clock;
pub mod drops;
pub mod factory;
pub mod fluid_jar;
pub mod glass;
pub mod haze;
pub mod heat_shimmer;
pub mod kawase;
pub mod material;
pub mod prism;
pub mod provider;
pub mod ripple;
pub mod water;
