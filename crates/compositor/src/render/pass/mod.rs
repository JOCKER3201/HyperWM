// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The module tree of the render pass and its elements.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (the
// overview's element: unit overview-render). The element data structs and the
// trivial elements are the architect's contract.

pub mod backdrop_scope_pass_element;
pub mod border_pass_element;
pub mod clear_pass_element;
pub mod framebuffer_element;
pub mod inner_glow_pass_element;
pub mod overview_pass_element;
pub mod pass;
pub mod pass_element;
pub mod pre_blur_element;
pub mod rect_pass_element;
pub mod renderer_hints_pass_element;
pub mod shadow_pass_element;
pub mod surface_pass_element;
pub mod tex_pass_element;
pub mod texture_matte_element;
pub mod transformed_window_pass_element;
