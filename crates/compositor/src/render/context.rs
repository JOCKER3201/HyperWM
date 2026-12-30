// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// The context is passed as `&RenderContext`; its members are `Mut` (it lives inside the renderer, which is reached through a global, and nested draws save and restore the render data).
// The main pass is an `Up<RenderPass>` and the current pass a `Wp<RenderPass>` (null: the main pass), so that a transformed window's nested pass can be routed to without a raw pointer; the slot is shared (`Rc`) so that the scope guard of `redirect_pass` can restore it after the borrow of the context ends.
// `vk` holds the Vulkan backend's per-session flags.
// The colour-management settings cache keys on the surface's address (`Sp::addr`).
// The context and the render data scope are neither copyable nor movable; the Rust types implement neither `Clone` nor `Copy`, and `RenderDataScope` borrows its context.

use std::rc::Rc;

use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_utils::memory::{Mut, Sp, Up, Wp};

use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::rassert;
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::backdrop_scope_pass_element::BackdropScope;
use crate::render::pass::pass::RenderPass;
use crate::render::renderbuffer::IRenderbuffer;
use crate::render::scene_resources::SceneResources;
use crate::render::surface_buffer_use::SurfaceBufferUse;
use crate::render::types::{CmSettings, RenderData, RenderMode};

/// The backdrop capture.
#[derive(Clone)]
pub struct BackdropCapture {
    pub scope: Sp<BackdropScope>,
    pub framebuffer: Sp<dyn IFramebuffer>,
}

/// The cm settings cache entry.
#[derive(Clone)]
pub struct CmSettingsCacheEntry {
    pub src_desc_id: u64,
    pub dst_desc_id: u64,
    /// read-only!! (the surface's address)
    pub surface_ptr: usize,
    pub modify_sdr: bool,
    pub sdr_min_luminance: f32,
    pub sdr_max_luminance: i32,
    pub settings: CmSettings,
}

impl Default for CmSettingsCacheEntry {
    fn default() -> Self {
        CmSettingsCacheEntry {
            src_desc_id: 0,
            dst_desc_id: 0,
            surface_ptr: 0,
            modify_sdr: false,
            sdr_min_luminance: -1.0,
            sdr_max_luminance: -1,
            settings: CmSettings::default(),
        }
    }
}

/// The backend's per-session flags.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BackendSessionState {
    pub fake_frame: bool,
    pub offloaded_framebuffer: bool,
    pub apply_final_shader: bool,
}

/// Restores the render data, the backdrop depth and the blur-queued flag when dropped.
pub struct RenderDataScope<'a> {
    ctx: &'a RenderContext,
    data: Option<RenderData>,
    backdrop_depth: usize,
    blur_should_render: bool,
}

impl<'a> RenderDataScope<'a> {
    /// Creates a new instance.
    pub fn new(ctx: &'a RenderContext) -> RenderDataScope<'a> {
        let data = ctx.data.get();
        let backdrop_depth = ctx.backdrop_captures.len();
        let resources = ctx.scene_resources();
        let blur_should_render = if resources.valid() {
            resources.blur_queued()
        } else {
            match data.monitor.try_pin() {
                Some(monitor) => monitor.blur_fb_should_render.get(),
                None => false,
            }
        };
        RenderDataScope {
            ctx,
            data: Some(data),
            backdrop_depth,
            blur_should_render,
        }
    }
}

impl Drop for RenderDataScope<'_> {
    /// Releases the resources.
    fn drop(&mut self) {
        // Nested draws may only pop captures they pushed, never inherited captures.
        rassert!(
            self.ctx.backdrop_captures.len() >= self.backdrop_depth,
            "Nested draw popped an inherited backdrop capture"
        );
        if let Some(data) = self.data.take() {
            let old = self.ctx.data.replace(data);
            drop(old);
        }
        let removed = self.ctx.backdrop_captures.with_mut(|captures| {
            if captures.len() > self.backdrop_depth {
                captures.split_off(self.backdrop_depth)
            } else {
                Vec::new()
            }
        });
        drop(removed);
        let resources = self.ctx.scene_resources();
        if resources.valid() {
            resources.set_blur_queued(self.blur_should_render);
        } else {
            let monitor = self.ctx.data.borrow().monitor.clone();
            if let Some(monitor) = monitor.try_pin() {
                monitor.blur_fb_should_render.set(self.blur_should_render);
            }
        }
    }
}

/// One reusable render session. Only `data` may be copied for nested draws.
pub struct RenderContext {
    /// The data.
    pub data: Mut<RenderData>,
    /// The pass.
    pub pass: Up<RenderPass>,
    /// The current pass.
    pub current_pass: Rc<Mut<Wp<RenderPass>>>,
    /// The mode.
    pub mode: Mut<RenderMode>,
    /// The current buffer.
    pub current_buffer: Mut<Sp<dyn IBuffer>>,
    /// The current renderbuffer.
    pub current_renderbuffer: Mut<Sp<dyn IRenderbuffer>>,

    /// Transfer to the backend's pending batch or
    /// submission before reset.
    pub used_async_buffers: Mut<Vec<SurfaceBufferUse>>,

    /// The backdrop captures.
    pub backdrop_captures: Mut<Vec<BackdropCapture>>,

    /// The cm settings cache.
    pub cm_settings_cache: Mut<Vec<CmSettingsCacheEntry>>,

    /// The block surface feedback.
    pub block_surface_feedback: Mut<bool>,
    /// The rendering snapshot.
    pub rendering_snapshot: Mut<bool>,
    /// The rendering capture.
    pub rendering_capture: Mut<bool>,
    /// The swapchain acquired.
    pub swapchain_acquired: Mut<bool>,

    /// The gl.
    pub vk: Mut<BackendSessionState>,

    /// The active.
    active: Mut<bool>,
    /// The scene resources.
    scene_resources: Mut<Sp<SceneResources>>,
    /// The frame time.
    frame_time: Mut<SteadyTp>,
}

impl Default for RenderContext {
    fn default() -> Self {
        RenderContext::new()
    }
}

impl Drop for RenderContext {
    /// Releases the resources.
    fn drop(&mut self) {
        // a panicking thread is already unwinding; asserting again would abort.
        if !std::thread::panicking() {
            rassert!(
                self.used_async_buffers.get_mut().is_empty(),
                "Render context destroyed with untransferred source buffer uses"
            );
        }
    }
}

impl RenderContext {
    /// Creates a new instance.
    pub fn new() -> RenderContext {
        RenderContext {
            data: Mut::new(RenderData::default()),
            pass: hyperwm_utils::memory::make_unique(RenderPass::default()),
            current_pass: Rc::new(Mut::new(Wp::null())),
            mode: Mut::new(RenderMode::Normal),
            current_buffer: Mut::new(Sp::null()),
            current_renderbuffer: Mut::new(Sp::null()),
            used_async_buffers: Mut::new(Vec::new()),
            backdrop_captures: Mut::new(Vec::new()),
            cm_settings_cache: Mut::new(Vec::new()),
            block_surface_feedback: Mut::new(false),
            rendering_snapshot: Mut::new(false),
            rendering_capture: Mut::new(false),
            swapchain_acquired: Mut::new(false),
            vk: Mut::new(BackendSessionState::default()),
            active: Mut::new(false),
            scene_resources: Mut::new(Sp::null()),
            frame_time: Mut::new(SteadyTp::default()),
        }
    }

    pub fn begin(&self, resources: Sp<SceneResources>) -> bool {
        if self.active.get() {
            return false;
        }

        self.reset();
        self.scene_resources.set(resources);
        self.frame_time.set(steady_now());
        self.active.set(true);
        true
    }

    pub fn active(&self) -> bool {
        self.active.get()
    }

    pub fn reset(&self) {
        rassert!(
            self.used_async_buffers.is_empty(),
            "Render context reset with untransferred source buffer uses"
        );

        // Keep the scratch vector's allocation, but release the values it contains.
        let mut modifs = std::mem::take(&mut self.data.borrow_mut().render_modif.modifs);
        modifs.clear();
        let old = self.data.replace(RenderData::default());
        drop(old);
        self.data.borrow_mut().render_modif.modifs = modifs;

        self.pass.clear();
        self.current_pass.set(Wp::null());
        self.mode.set(RenderMode::Normal);
        self.current_buffer.reset();
        self.current_renderbuffer.reset();
        // the scratch vectors keep their allocations (`RenderContext::reset` clears them)
        let captures: Vec<BackdropCapture> =
            self.backdrop_captures.borrow_mut().drain(..).collect();
        drop(captures);
        let cache: Vec<CmSettingsCacheEntry> =
            self.cm_settings_cache.borrow_mut().drain(..).collect();
        drop(cache);
        self.scene_resources.reset();
        self.frame_time.set(SteadyTp::default());
        self.block_surface_feedback.set(false);
        self.rendering_snapshot.set(false);
        self.rendering_capture.set(false);
        self.swapchain_acquired.set(false);
        self.vk.set(BackendSessionState::default());
        self.active.set(false);
    }

    pub fn scene_resources(&self) -> Sp<SceneResources> {
        self.scene_resources.get()
    }

    pub fn read_only_effects(&self) -> bool {
        let resources = self.scene_resources.get();
        resources.valid() && resources.isolated()
    }

    pub fn should_render_content(&self, no_screen_share: bool) -> bool {
        !self.rendering_capture.get() || !no_screen_share
    }

    pub fn effect_time(&self) -> SteadyTp {
        if self.read_only_effects() {
            self.frame_time.get()
        } else {
            steady_now()
        }
    }

    /// Nested draws retain session routing, source buffers and persistent caches.
    pub fn save_draw_state(&self) -> RenderDataScope<'_> {
        RenderDataScope::new(self)
    }
}
