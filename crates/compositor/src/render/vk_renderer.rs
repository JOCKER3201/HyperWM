// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md.
//
// `VkRenderer` is the Vulkan backend of `render::renderer::Renderer` (`IRendererImpl`, type `RendererType::Vk`); it draws through `render::vulkan::G_VULKAN` on hyperwm-vulkan's shared context.
// Text and images come from hypertk-text and hypertk-image as ARGB8888 pixels and go through `create_texture_argb` (docs/PICTURE.md, "The renderer").
// There is no graphics context to release or make current: unsetting it and `init_render`'s make-current step are no-ops.
// The software check reads the device type (VK_PHYSICAL_DEVICE_TYPE_CPU); waiting for the GPU is `VulkanImpl::finish` and flushing it `VulkanImpl::flush`.

use std::cell::RefCell;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_backend::buffer::buffer::{DmabufAttrs, IBuffer};
use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, Wp, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::log;
use crate::rassert;
use crate::render::blur::provider::BlurContext;
use crate::render::context::RenderContext;
use crate::render::element_renderer::IElementRenderer;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderbuffer::IRenderbuffer;
use crate::render::renderer::{IRendererImpl, Renderer, RendererType};
use crate::render::surface_buffer_use::{
    SurfaceBufferUse, attach_surface_buffer_release_fences, merge_surface_buffer_uses,
    release_surface_buffers_on_readable,
};
use crate::render::sync_fd_manager::ISyncFdManager;
use crate::render::texture::ITexture;
use crate::render::types::{RenderMode, RenderResult};
use crate::render::vk::vk_element_renderer::VkElementRenderer;
use crate::render::vk::vk_framebuffer::VkFramebuffer;
use crate::render::vk::vk_renderbuffer::VkRenderbuffer;
use crate::render::vk::vk_texture::{VkTexture, into_texture};
use crate::render::vulkan::{G_VULKAN, VkSync};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// Whether `end_render` waits for the GPU when the device exports no
/// sync_file. No Vulkan driver syncs imported dmabufs implicitly, so the
/// renderer waits on every device (the arguments name the cases that wait
/// for a reason of their own: NVIDIA with `opengl:nvidia_anti_flicker` and
/// software renderers).
pub fn waits_for_gpu_without_sync_file(
    is_nvidia: bool,
    nvidia_anti_flicker: bool,
    is_software: bool,
) -> bool {
    // Waiting is needed on every device, not only for `(is_nvidia && nvidia_anti_flicker) || is_software`: Vulkan
    // does not sync imported dmabufs implicitly (see above).
    let _ = (is_nvidia, nvidia_anti_flicker, is_software);
    true
}

/// On Vulkan.
#[derive(Default)]
pub struct VkRenderer {
    /// The element renderer.
    pub element_renderer: RefCell<Up<dyn IElementRenderer>>,
    /// The blur provider of `render::vk::blur` (unit blur).
    pub blur: RefCell<Up<dyn crate::render::blur::provider::IBlurProvider>>,
    /// The pre render listener.
    pub pre_render_listener: RefCell<Option<ListenerHandle>>,
    /// FULL_FAKE and aborted draws share the
    /// backend's command stream.
    pub pending_buffer_uses: RefCell<Vec<SurfaceBufferUse>>,
}

impl hyperwm_utils::memory::Object for VkRenderer {
    /// The renderer is destroyed before the Vulkan backend. Complete even submissions whose
    /// readable callbacks will only be discarded during event-loop teardown.
    fn destructor(&self) {
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        let uses = std::mem::take(&mut *self.pending_buffer_uses.borrow_mut());
        drop(uses);
    }
}
hyperwm_utils::impl_castable!(VkRenderer: dyn IRendererImpl);

impl VkRenderer {
    /// Creates the element renderer and the blur provider and listens to the monitors' pre-render
    /// signal.
    pub fn new() -> VkRenderer {
        let r = VkRenderer {
            element_renderer: RefCell::new(upcast!(
                make_unique(VkElementRenderer::default()),
                dyn IElementRenderer
            )),
            blur: RefCell::new(Up::null()),
            pre_render_listener: RefCell::new(None),
            pending_buffer_uses: RefCell::new(Vec::new()),
        };
        // KMS can be display-only; classify the active renderer instead of the DRM driver.
        // (the software flag is the renderer's, set by render-core from
        // `VulkanImpl::is_software` when it creates the renderer)

        r.refresh_blur_provider_impl();
        let listener = crate::event::event_bus::bus()
            .events
            .render
            .pre
            .listen(|monitor| {
                if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                    let backend = renderer.backend.downgrade();
                    let vk = hyperwm_utils::memory::dynamic_pointer_cast::<VkRenderer, _>(&backend);
                    if let Some(vk) = vk.try_pin() {
                        vk.pre_render(monitor);
                    }
                }
            });
        *r.pre_render_listener.borrow_mut() = Some(listener);
        r
    }

    /// The body of `refresh_blur_provider` (also run by the constructor).
    fn refresh_blur_provider_impl(&self) {
        let pblurtype = ConfigValue::<Integer>::new("decoration:blur:variant");

        let type_ = blur_type_from(pblurtype.get());
        if let Some(b) = self.blur.borrow().try_deref()
            && b.type_() == type_
        {
            return;
        }

        let provider = create_blur_provider(type_);
        *self.blur.borrow_mut() = provider;
    }

    pub fn pre_render(&self, monitor: &MonitorSp) {
        let pblurnewoptimize = ConfigValue::<Integer>::new("decoration:blur:new_optimizations");
        let pblurxray = ConfigValue::<Integer>::new("decoration:blur:xray");
        let pblur = ConfigValue::<Integer>::new("decoration:blur:enabled");

        // Resource changes can invalidate the blur framebuffer, so resolve them before checking its state.
        let _ = monitor.resources();

        if pblurnewoptimize.get() == 0 || !monitor.blur_fb_dirty.get() || pblur.get() == 0 {
            return;
        }

        if !monitor.solitary_client.get().expired() {
            return;
        }

        let window_should_be_blurred = |pwindow: &crate::desktop::desktop_types::WindowSp| -> bool {
            if !pwindow.valid()
                || pwindow
                    .rule_applicator
                    .no_blur()
                    .borrow()
                    .value_or_default()
            {
                return false;
            }

            if pwindow.wl_surface().small() && !pwindow.wl_surface().fill_ignore_small.get() {
                return true;
            }

            let psurface = pwindow.wl_surface().resource();
            let pworkspace = pwindow.workspace.get();
            use crate::desktop::view::window::window::WindowAlpha;
            let p = pwindow.presentation();
            let a = p.alpha_value(WindowAlpha::Fade)
                * p.alpha_value(WindowAlpha::Fullscreen)
                * p.alpha_value(WindowAlpha::Layout)
                * p.alpha_value(WindowAlpha::Active)
                * pworkspace.alpha.pin().value();

            if a < 1.0 {
                return true;
            }

            let (size, opaque) = {
                let c = psurface.current.borrow();
                (c.size, c.opaque.clone())
            };
            let surfbox = CBox::new(0.0, 0.0, size.x, size.y);
            let mut inverse_opaque = opaque;
            inverse_opaque.invert(&surfbox);
            inverse_opaque.intersect_rect(0.0, 0.0, size.x, size.y);
            !inverse_opaque.empty()
        };

        let mut has_windows = false;
        for w in crate::desktop::state::window_state::window_state().windows() {
            let xray_rule = w.rule_applicator.xray().borrow().clone();
            let xray = if xray_rule.has_value() {
                xray_rule.value_or_default()
            } else {
                pblurxray.get() != 0
            };
            let ws = w.workspace.get();
            let on_active_workspace = ws.valid()
                && (ws == monitor.active_workspace.get()
                    || ws == monitor.active_special_workspace.get());
            if !on_active_workspace
                || !w.mapped()
                || !w.accepts_input()
                || !crate::desktop::view::types::alpha_modifiable::IAlphaModifiable::alpha_non_zero(
                    &*w,
                )
                || ((w.is_floating() || w.on_special_workspace()) && !xray)
                || !window_should_be_blurred(&w)
            {
                continue;
            }

            has_windows = true;
            break;
        }

        if !has_windows {
            use crate::state::monitor_state_tracker::IMonitorStateTracker;
            'outer: for m in crate::state::monitor_state::monitor_state().monitors() {
                for layer in m.layer_surface_layers.iter() {
                    if layer.snapshot().iter().any(|ls| {
                        ls.try_pin().is_some_and(|ls| {
                            ls.layer_surface.get().valid()
                                && ls
                                    .rule_applicator
                                    .borrow()
                                    .xray()
                                    .borrow()
                                    .value_or_default()
                        })
                    }) {
                        has_windows = true;
                        break 'outer;
                    }
                }
            }
        }

        if !has_windows {
            return;
        }

        crate::render::renderer::G_RENDERER
            .pin()
            .damage_monitor(monitor);
        monitor.blur_fb_should_render.set(true);
    }
}

/// `sc<eBlurType>(*PBLURTYPE)`.
fn blur_type_from(value: i64) -> crate::render::blur::provider::BlurType {
    use crate::render::blur::provider::BlurType as B;
    match value {
        1 => B::Frost,
        2 => B::Ripple,
        3 => B::Drops,
        4 => B::Water,
        5 => B::FluidJar,
        6 => B::Prism,
        7 => B::HeatShimmer,
        8 => B::Acrylic,
        9 => B::Aurora,
        10 => B::Haze,
        _ => B::DualKawase,
    }
}

fn create_blur_provider(
    type_: crate::render::blur::provider::BlurType,
) -> Up<dyn crate::render::blur::provider::IBlurProvider> {
    crate::render::vk::blur::factory::create_blur_provider(type_)
}

#[allow(clippy::too_many_arguments)]
impl IRendererImpl for VkRenderer {
    fn type_(&self) -> RendererType {
        RendererType::Vk
    }

    fn end_render(
        &self,
        r: &Renderer,
        rendering_done_callback: Option<Box<dyn FnOnce()>>,
    ) -> RenderResult {
        let ctx = &r.context;
        if !ctx.active() {
            log!(Err, "Cannot end rendering without an active render context");
            return RenderResult::default();
        }

        struct AbortGuard<'a> {
            r: &'a Renderer,
            finished: bool,
        }
        impl Drop for AbortGuard<'_> {
            fn drop(&mut self) {
                if !self.finished {
                    self.r.abort_render();
                }
            }
        }
        let mut cleanup = AbortGuard { r, finished: false };

        let pmonitor = ctx.data.borrow().monitor.lock();
        let mode = ctx.mode.get();

        let damage = ctx.data.borrow().damage.clone();
        let rendered = ctx.pass.render(ctx, &damage);
        ctx.data.borrow_mut().damage = rendered;

        let vkimpl = G_VULKAN.pin();
        if mode != RenderMode::ToBufferReadOnly {
            vkimpl.end(ctx);
        }

        let result = RenderResult {
            final_damage: ctx.data.borrow().damage.clone(),
        };

        if mode == RenderMode::Normal && pmonitor.valid() {
            pmonitor
                .output
                .get()
                .output_base()
                .state
                .set_buffer(ctx.current_buffer.get());
        }

        // All draws use the same command stream, so this submission also covers earlier
        // snapshots and aborted draws. Detach their locks before resetting the session.
        {
            let mut pending = self.pending_buffer_uses.borrow_mut(); // leaf
            let mut used = ctx.used_async_buffers.borrow_mut(); // leaf
            merge_surface_buffer_uses(&mut pending, &mut used);
        }
        let mut completed_buffers = if mode == RenderMode::FullFake {
            Vec::new()
        } else {
            std::mem::take(&mut *self.pending_buffer_uses.borrow_mut())
        };

        // Callbacks may begin another render. Release this session before invoking them.
        r.finish_render();
        cleanup.finished = true;
        drop(cleanup);

        if mode == RenderMode::FullFake {
            return result;
        }

        if !self.explicit_sync_supported(r) {
            log!(
                Trace,
                "renderer: Explicit sync unsupported, falling back to implicit in end_render"
            );

            // nvidia doesn't have implicit sync, so we have to explicitly wait here, llvmpipe and other software renderer seems to bug out as well.
            // Vulkan has no implicit sync on imported dmabufs on any driver (a GL driver attaches its fences to the
            // buffers' reservation objects, a Vulkan driver does not): without a sync_file
            // the clients' buffers released below and the output buffer committed next would still be read and
            // written by the GPU, so the renderer waits for the submission on every device (on NVIDIA with
            // opengl:nvidia_anti_flicker and on software renderers it is needed for the same reason).
            let pnvidiaantiflicker = ConfigValue::<Integer>::new("opengl:nvidia_anti_flicker");
            if waits_for_gpu_without_sync_file(
                r.is_nvidia(),
                pnvidiaantiflicker.get() != 0,
                vkimpl.is_software(),
            ) {
                vkimpl.finish();
            } else {
                vkimpl.flush(None, None); // mark an implicit sync point
            }

            completed_buffers.clear(); // release all buffer refs and hope implicit sync works
            if let Some(cb) = rendering_done_callback {
                cb();
            }

            return result;
        }

        let egl_sync = self.create_sync_fd_manager(r);
        if egl_sync.valid() && egl_sync.is_valid() {
            let completion_fd = egl_sync.duplicate_fd();
            let mut async_release_ready = false;
            if completion_fd.is_valid() {
                let mut attach = |fd: &hyperwm_utils::os::FileDescriptor| {
                    async_release_ready =
                        attach_surface_buffer_release_fences(&mut completed_buffers, fd);
                };
                egl_sync.with_fd(&mut attach);
            }
            if mode == RenderMode::Normal && pmonitor.valid() {
                pmonitor.in_fence.set(egl_sync.take_fd());
                let fd = pmonitor.in_fence.with(|f| f.get());
                pmonitor
                    .output
                    .get()
                    .output_base()
                    .state
                    .set_explicit_in_fence(fd);
            }

            // This may run inline. Finish all monitor bookkeeping before handing off.
            drop(egl_sync);
            if !async_release_ready {
                log!(
                    Err,
                    "renderer: Failed to prepare release fences, waiting for GPU completion"
                );
                // A missing completion FD or release fence cannot protect explicit-sync clients.
                vkimpl.finish();
                completed_buffers.clear();
                if let Some(cb) = rendering_done_callback {
                    cb();
                }
                return result;
            }

            release_surface_buffers_on_readable(
                completion_fd,
                completed_buffers,
                rendering_done_callback.unwrap_or_else(|| Box::new(|| {})),
            );
        } else {
            log!(
                Err,
                "renderer: Explicit sync failed, waiting for GPU completion"
            );

            // Without a fence, explicit-sync clients need GPU completion before release.
            vkimpl.finish();

            if mode == RenderMode::Normal && pmonitor.valid() {
                pmonitor
                    .in_fence
                    .set(hyperwm_utils::os::FileDescriptor::default());
                pmonitor
                    .output
                    .get()
                    .output_base()
                    .state
                    .reset_explicit_fences();
            }

            drop(egl_sync);
            completed_buffers.clear();
            if let Some(cb) = rendering_done_callback {
                cb();
            }
        }

        result
    }

    fn abort_render(&self, r: &Renderer) {
        // Immediate draws may already have sampled these buffers. A later submission
        // (or shutdown) must synchronize them, without reporting a completed frame.
        {
            let mut pending = self.pending_buffer_uses.borrow_mut(); // leaf
            let mut used = r.context.used_async_buffers.borrow_mut(); // leaf
            merge_surface_buffer_uses(&mut pending, &mut used);
        }
        crate::render::renderer::renderer_abort_render_base(r);
    }

    fn create_sync_fd_manager(&self, r: &Renderer) -> Up<dyn ISyncFdManager> {
        let _ = r;
        let sync = VkSync::create();
        if !sync.valid() {
            return Up::null();
        }
        upcast!(sync, dyn ISyncFdManager)
    }

    fn element_renderer(&self, r: &Renderer) -> Wp<dyn IElementRenderer> {
        let _ = r;
        self.element_renderer.borrow().downgrade()
    }

    fn create_stencil_texture(&self, r: &Renderer, width: i32, height: i32) -> Sp<dyn ITexture> {
        let _ = r;
        let tex = into_texture(VkTexture::new(false));
        tex.allocate(&Vector2D::new(width as f64, height as f64), 0);

        tex
    }

    fn create_texture_empty(&self, r: &Renderer, opaque: bool) -> Sp<dyn ITexture> {
        let _ = r;
        into_texture(VkTexture::new(opaque))
    }

    fn create_texture_pixels(
        &self,
        r: &Renderer,
        drm_format: u32,
        pixels: *mut u8,
        stride: u32,
        size: &Vector2D,
        keep_data_copy: bool,
        opaque: bool,
    ) -> Sp<dyn ITexture> {
        let _ = r;
        let len = if pixels.is_null() {
            0
        } else {
            stride as usize * size.y.max(0.0) as usize
        };
        let data: &[u8] = if len == 0 {
            &[]
        } else {
            // SAFETY: the caller's contract: `pixels` holds `size.y` rows of
            // `stride` bytes for the duration of the call.
            unsafe { std::slice::from_raw_parts(pixels as *const u8, len) }
        };
        into_texture(VkTexture::from_pixels(
            drm_format,
            data,
            stride,
            size,
            keep_data_copy,
            opaque,
        ))
    }

    fn create_texture_dmabuf(
        &self,
        r: &Renderer,
        attrs: &DmabufAttrs,
        opaque: bool,
    ) -> Sp<dyn ITexture> {
        let _ = r;
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return Sp::null();
        };
        let planes = attrs.planes.clamp(0, 4) as usize;
        let mut refs = Vec::with_capacity(planes);
        for i in 0..planes {
            if attrs.fds[i] < 0 {
                return Sp::null();
            }
            // SAFETY: the attributes borrow descriptors their buffer keeps
            // open for the duration of this call (the backend's contract).
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(attrs.fds[i]) };
            refs.push((fd, attrs.offsets[i], attrs.strides[i]));
        }
        let import = hyperwm_vulkan::DmabufImport {
            width: attrs.size.x.max(0.0) as u32,
            height: attrs.size.y.max(0.0) as u32,
            fourcc: attrs.format,
            modifier: attrs.modifier,
            planes: &refs,
        };
        // createEGLImage
        let texture = match hyperwm_vulkan::Texture::from_dmabuf(&vkimpl.context(), &import) {
            Ok(t) => t,
            Err(e) => {
                log!(Err, "Vulkan: dmabuf import failed: {}", e);
                return Sp::null();
            }
        };
        into_texture(VkTexture::from_dmabuf(
            &attrs.size,
            attrs.format,
            texture,
            opaque,
        ))
    }

    fn create_texture_argb(
        &self,
        r: &Renderer,
        width: i32,
        height: i32,
        data: &[u8],
    ) -> Sp<dyn ITexture> {
        let _ = r;
        let tex = VkTexture::new(false);
        let size = Vector2D::new(width as f64, height as f64);

        // FIXME assume DRM_FORMAT_ARGB8888: copy the data to a texture we have
        let format = hyperwm_drm::DRM_FORMAT_ARGB8888;
        tex.texture_base().size.set(size);
        tex.texture_base().drm_format.set(format);
        let stride = width.max(0) as u32 * 4;
        if width > 0 && height > 0 && data.len() >= stride as usize * height as usize {
            let t = VkTexture::from_pixels(format, data, stride, &size, false, false);
            return into_texture(t);
        }
        log!(
            Err,
            "create_texture_argb(w, h, data): {} bytes for {}x{}",
            data.len(),
            width,
            height
        );
        into_texture(tex)
    }

    fn create_texture_lut3d(&self, r: &Renderer, lut3d: &[f32], n: usize) -> Sp<dyn ITexture> {
        let _ = r;
        into_texture(VkTexture::from_lut3d(lut3d, n))
    }

    fn explicit_sync_supported(&self, r: &Renderer) -> bool {
        let _ = r;
        G_VULKAN.pin().explicit_sync_supported()
    }

    fn fp16_supported(&self, r: &Renderer) -> bool {
        let _ = r;
        G_VULKAN.pin().fp16_supported()
    }

    fn get_drm_formats(&self, r: &Renderer) -> Vec<DrmFormat> {
        let _ = r;
        G_VULKAN.pin().get_drm_formats()
    }

    fn get_drm_format_modifiers(&self, r: &Renderer, format: u32) -> Vec<u64> {
        let _ = r;
        G_VULKAN.pin().get_drm_format_modifiers(format)
    }

    fn create_fb(&self, r: &Renderer, name: &str) -> Sp<dyn IFramebuffer> {
        let _ = r;
        upcast!(VkFramebuffer::create(name), dyn IFramebuffer)
    }

    fn disable_scissor(&self, r: &Renderer) {
        let _ = r;
        G_VULKAN.pin().disable_scissor();
    }

    fn blend(&self, r: &Renderer, enabled: bool) {
        let _ = r;
        G_VULKAN.pin().blend(enabled);
    }

    fn draw_shadow(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let _ = r;
        G_VULKAN.pin().render_rounded_shadow(
            ctx,
            box_,
            round,
            rounding_power,
            range,
            color,
            a,
            presentation,
        );
    }

    fn draw_shadow_lerp(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let _ = r;
        G_VULKAN.pin().render_rounded_shadow_lerp(
            ctx,
            box_,
            round,
            rounding_power,
            range,
            grad1,
            grad2,
            lerp,
            a,
            presentation,
        );
    }

    fn draw_glow(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        a: f32,
    ) {
        let _ = r;
        G_VULKAN
            .pin()
            .render_inner_glow(ctx, box_, round, rounding_power, range, color, 0, a);
    }

    fn draw_glow_lerp(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
    ) {
        let _ = r;
        G_VULKAN.pin().render_inner_glow_lerp(
            ctx,
            box_,
            round,
            rounding_power,
            range,
            grad1,
            grad2,
            lerp,
            0,
            a,
        );
    }

    fn set_viewport(&self, r: &Renderer, x: i32, y: i32, width: i32, height: i32) {
        let _ = r;
        G_VULKAN.pin().set_viewport(x, y, width, height);
    }

    fn get_blur_texture_monitor(&self, r: &Renderer, monitor: MonitorWp) -> Sp<dyn ITexture> {
        let _ = r;
        monitor.pin().resources().pin().blur_fb.get_texture()
    }

    fn blur_framebuffer(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        source: Sp<dyn IFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<dyn IFramebuffer> {
        let _ = r;
        let blur = self.blur.borrow();
        rassert!(blur.valid(), "Cannot blur without a blur provider");
        blur.blur(ctx, source, strength, original_damage, context)
    }

    fn refresh_blur_provider(&self, r: &Renderer) {
        let _ = r;
        self.refresh_blur_provider_impl();
    }

    fn expand_blur_damage(&self, r: &Renderer, damage: &mut Region, multiplier: f32) {
        let _ = r;
        let blur = self.blur.borrow();
        rassert!(
            blur.valid(),
            "Cannot expand blur damage without a blur provider"
        );
        blur.expand_damage(damage, multiplier);
    }

    fn blur_provider_is_animated(&self, r: &Renderer, ctx: &RenderContext) -> bool {
        let _ = r;
        let blur = self.blur.borrow();
        blur.valid() && blur.is_animated(ctx)
    }

    fn blur_provider_requires_live_blur(&self, r: &Renderer) -> bool {
        let _ = r;
        let blur = self.blur.borrow();
        blur.valid() && blur.requires_live_blur()
    }

    fn reload_shaders(&self, r: &Renderer, path: &str) -> bool {
        let _ = r;
        G_VULKAN.pin().init_shaders(path)
    }

    fn render_off_to_main(&self, r: &Renderer, ctx: &RenderContext, off: Sp<dyn IFramebuffer>) {
        let _ = r;
        G_VULKAN.pin().render_off_to_main(ctx, off);
    }

    fn get_or_create_renderbuffer_internal(
        &self,
        r: &Renderer,
        buffer: Sp<dyn IBuffer>,
        fmt: u32,
    ) -> Sp<dyn IRenderbuffer> {
        let _ = r;
        upcast!(VkRenderbuffer::create(buffer, fmt), dyn IRenderbuffer)
    }

    fn begin_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        simple: bool,
    ) -> bool {
        let _ = r;
        let rb = ctx.current_renderbuffer.get();
        rb.bind();
        ctx.data.borrow_mut().current_fb = rb.get_fb();
        let vkimpl = G_VULKAN.pin();
        if simple {
            vkimpl.begin_simple(ctx, monitor, damage, rb, Sp::null());
        } else {
            return vkimpl.begin(ctx, monitor, damage, Sp::null(), None);
        }

        true
    }

    fn begin_full_fake_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
    ) -> bool {
        self.init_render(r);

        rassert!(fb.valid(), "Cannot render FULL_FAKE without a provided fb!");
        r.bind_fb(ctx, fb.clone());
        let vkimpl = G_VULKAN.pin();
        if simple {
            vkimpl.begin_simple(ctx, monitor, damage, Sp::null(), fb);
        } else {
            return vkimpl.begin(ctx, monitor, damage, fb, None);
        }
        true
    }

    fn init_render(&self, r: &Renderer) {
        let _ = r;
    }

    fn init_render_buffer(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        buffer: Sp<dyn IBuffer>,
        fmt: u32,
    ) -> bool {
        let rb = r.backend.get_or_create_renderbuffer(r, buffer, fmt);
        if !rb.valid() {
            log!(Err, "get_or_create_renderbuffer failed for {:#x}", fmt);
        }
        ctx.current_renderbuffer.set(rb.clone());

        rb.valid()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_device_without_sync_files_waits_for_the_gpu() {
        // A hardware device other than NVIDIA with opengl:nvidia_anti_flicker
        // could flush and rely on implicit sync of the buffers; Vulkan syncs
        // imported dmabufs implicitly on no driver, so that case waits as well,
        // and the other cases stay waiting.
        for is_nvidia in [false, true] {
            for anti_flicker in [false, true] {
                for is_software in [false, true] {
                    assert!(
                        waits_for_gpu_without_sync_file(is_nvidia, anti_flicker, is_software),
                        "nvidia {is_nvidia}, anti-flicker {anti_flicker}, software {is_software}"
                    );
                }
            }
        }
    }
}
