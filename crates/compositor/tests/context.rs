// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// Test names are `render_context_<name>`.
// The passes on the stack are `Up<RenderPass>`s, so that `redirect_pass` can route to them through a `Wp`; `&current_pass(ctx) == &pass` compares the weak pointers.
// `RenderContext`, `RenderDataScope` and `TempFramebufferScope` implement neither `Clone` nor `Copy`, and the scopes borrow their context.
// A nested draw that fails is a closure that panics, caught with `catch_unwind`; the scopes restore the state while unwinding.
// A failure in the fakes is a panic.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use hyperwm_backend::buffer::buffer::{BufferBase, BufferType, IBuffer};
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::context::{BackdropCapture, BackendSessionState, RenderContext};
use hyperwm_compositor::render::element_renderer::{IElementRenderer, draw_element};
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::pass::backdrop_scope_pass_element::{
    BackdropScope, BackdropScopeAction, BackdropScopePassElement,
};
use hyperwm_compositor::render::pass::border_pass_element::{BorderData, BorderPassElement};
use hyperwm_compositor::render::pass::clear_pass_element::ClearPassElement;
use hyperwm_compositor::render::pass::framebuffer_element::FramebufferElement;
use hyperwm_compositor::render::pass::inner_glow_pass_element::InnerGlowPassElement;
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::pass::pass_element::{
    IPassElement, PassElementBase, PassElementType,
};
use hyperwm_compositor::render::pass::pre_blur_element::PreBlurElement;
use hyperwm_compositor::render::pass::rect_pass_element::RectPassElement;
use hyperwm_compositor::render::pass::shadow_pass_element::ShadowPassElement;
use hyperwm_compositor::render::pass::tex_pass_element::TexPassElement;
use hyperwm_compositor::render::pass::texture_matte_element::TextureMatteElement;
use hyperwm_compositor::render::pass::transformed_window_pass_element::{
    TransformedWindowData, TransformedWindowPassElement,
};
use hyperwm_compositor::render::renderbuffer::{IRenderbuffer, RenderbufferBase};
use hyperwm_compositor::render::renderer::Renderer;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::render::types::{
    RenderData, RenderMode, RenderModif, RenderProjectionType,
};
use hyperwm_utils::math::{CBox, Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::upcast;

fn region(x: f64, y: f64, w: f64, h: f64) -> Region {
    Region::from_box(&CBox::new(x, y, w, h))
}

/// `ContextMetadataElement`.
struct ContextMetadataElement {
    base: PassElementBase,
}

impl ContextMetadataElement {
    fn new() -> ContextMetadataElement {
        ContextMetadataElement {
            base: PassElementBase::default(),
        }
    }
}

impl Object for ContextMetadataElement {}
hyperwm_utils::impl_castable!(ContextMetadataElement: dyn IPassElement);

impl IPassElement for ContextMetadataElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        ctx.rendering_snapshot.get()
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        !ctx.rendering_snapshot.get()
    }

    fn pass_name(&self) -> &'static str {
        "ContextMetadataElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
}

fn metadata() -> Up<dyn IPassElement> {
    upcast!(make_unique(ContextMetadataElement::new()), dyn IPassElement)
}

/// `ContextChildrenElement`.
struct ContextChildrenElement {
    base: PassElementBase,
    parent: bool,
}

impl Object for ContextChildrenElement {}
hyperwm_utils::impl_castable!(ContextChildrenElement: dyn IPassElement);

impl IPassElement for ContextChildrenElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        ctx.data.borrow_mut().mouse_zoom_factor += 1.0;
        let mut children: Vec<Up<dyn IPassElement>> = Vec::new();
        if self.parent {
            children.push(children_element(false));
        } else {
            children.push(upcast!(
                make_unique(BorderPassElement::new(BorderData::default())),
                dyn IPassElement
            ));
        }
        children
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        ctx.rendering_snapshot.get()
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        !ctx.rendering_snapshot.get()
    }

    fn pass_name(&self) -> &'static str {
        "ContextMetadataElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
}

fn children_element(parent: bool) -> Up<dyn IPassElement> {
    upcast!(
        make_unique(ContextChildrenElement {
            base: PassElementBase::default(),
            parent,
        }),
        dyn IPassElement
    )
}

/// `ContextElementRenderer`.
#[derive(Default)]
struct ContextElementRenderer {
    draws: Cell<usize>,
}

impl Object for ContextElementRenderer {}
hyperwm_utils::impl_castable!(ContextElementRenderer: dyn IElementRenderer);

impl IElementRenderer for ContextElementRenderer {
    fn draw_border(&self, ctx: &RenderContext, _: Wp<BorderPassElement>, damage: &Region) {
        self.draws.set(self.draws.get() + 1);
        assert_eq!(ctx.data.borrow().mouse_zoom_factor, 5.0);
        assert_eq!(damage.copy().get_extents(), CBox::new(1.0, 2.0, 3.0, 4.0));
        ctx.data.borrow_mut().clip_box = damage.copy().get_extents();
    }
    fn draw_clear(&self, _: &RenderContext, _: Wp<ClearPassElement>, _: &Region) {
        panic!("unexpected clear");
    }
    fn draw_framebuffer(&self, _: &RenderContext, _: Wp<FramebufferElement>, _: &Region) {
        panic!("unexpected framebuffer");
    }
    fn draw_pre_blur(&self, _: &RenderContext, _: Wp<PreBlurElement>, _: &Region) {
        panic!("unexpected pre-blur");
    }
    fn draw_rect(&self, _: &RenderContext, _: Wp<RectPassElement>, _: &Region) {
        panic!("unexpected rect");
    }
    fn draw_shadow(&self, _: &RenderContext, _: Wp<ShadowPassElement>, _: &Region) {
        panic!("unexpected shadow");
    }
    fn draw_inner_glow(&self, _: &RenderContext, _: Wp<InnerGlowPassElement>, _: &Region) {
        panic!("unexpected inner glow");
    }
    fn draw_tex(&self, _: &RenderContext, _: Wp<TexPassElement>, _: &Region) {
        panic!("unexpected texture");
    }
    fn draw_texture_matte(&self, _: &RenderContext, _: Wp<TextureMatteElement>, _: &Region) {
        panic!("unexpected texture matte");
    }
}

#[test]
fn render_context_nested_pass_metadata_uses_supplied_context() {
    let first = RenderContext::new();
    let second = RenderContext::new();
    first.rendering_snapshot.set(true);
    let nested = make_unique(RenderPass::default());
    nested.add(metadata());
    let element = TransformedWindowPassElement::new(TransformedWindowData {
        pass: nested,
        ..TransformedWindowData::default()
    });

    assert!(element.needs_live_blur(&first));
    assert!(!element.needs_precompute_blur(&first));
    assert!(!element.needs_live_blur(&second));
    assert!(element.needs_precompute_blur(&second));
    assert!(element.needs_live_blur(&first));
}

#[test]
fn render_context_routing_is_per_context_and_restores_nested_destinations() {
    let first = RenderContext::new();
    let second = RenderContext::new();
    let outer = make_unique(RenderPass::default());
    let inner = make_unique(RenderPass::default());
    let outer_guard = Renderer::redirect_pass(&first, outer.downgrade());
    assert!(Renderer::current_pass(&first) == outer.downgrade());
    assert!(Renderer::current_pass(&second) == second.pass.downgrade());

    Renderer::add_pass_element(&first, metadata());
    Renderer::add_pass_element(&second, metadata());
    {
        let _inner_guard = Renderer::redirect_pass(&first, inner.downgrade());
        Renderer::add_pass_element(&first, metadata());
        assert!(Renderer::current_pass(&first) == inner.downgrade());
        assert!(Renderer::current_pass(&second) == second.pass.downgrade());
    }
    assert!(Renderer::current_pass(&first) == outer.downgrade());
    assert!(outer.single());
    assert!(inner.single());
    assert!(second.pass.single());
    assert!(!first.pass.single());
    drop(outer_guard);
    assert!(Renderer::current_pass(&first) == first.pass.downgrade());
}

#[test]
fn render_context_custom_children_and_backend_receive_supplied_context() {
    let first = RenderContext::new();
    let second = RenderContext::new();
    second.data.borrow_mut().mouse_zoom_factor = 3.0;
    let renderer = ContextElementRenderer::default();
    let parent = children_element(true);
    draw_element(
        &renderer,
        &second,
        parent.downgrade(),
        &region(1.0, 2.0, 3.0, 4.0),
    );

    assert_eq!(renderer.draws.get(), 1);
    assert_eq!(second.data.borrow().mouse_zoom_factor, 5.0);
    assert_eq!(second.data.borrow().clip_box, CBox::new(1.0, 2.0, 3.0, 4.0));
    assert_eq!(first.data.borrow().mouse_zoom_factor, 1.0);
    assert!(first.data.borrow().clip_box.empty());
}

/// `ContextTestFramebuffer`: ownership tests only, any actual framebuffer
/// operation is unexpected.
#[derive(Default)]
struct ContextTestFramebuffer {
    base: FramebufferBase,
}

impl Object for ContextTestFramebuffer {}
hyperwm_utils::impl_castable!(ContextTestFramebuffer: dyn IFramebuffer);

impl IFramebuffer for ContextTestFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {
        panic!("Unexpected framebuffer release");
    }
    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        panic!("Unexpected framebuffer readback");
    }
    fn bind(&self) {
        panic!("Unexpected framebuffer bind");
    }
    fn add_stencil(&self, _: Sp<dyn ITexture>) {
        panic!("Unexpected stencil attachment");
    }
    fn internal_alloc(&self, _: i32, _: i32, _: DrmFormatCode) -> bool {
        panic!("Unexpected framebuffer allocation");
    }
}

fn test_framebuffer() -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(ContextTestFramebuffer::default()),
        dyn IFramebuffer
    )
}

/// `ContextTestBuffer`.
#[derive(Default)]
struct ContextTestBuffer {
    base: BufferBase,
}

impl Object for ContextTestBuffer {}
hyperwm_utils::impl_castable!(ContextTestBuffer: dyn IBuffer);

impl IBuffer for ContextTestBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        0
    }
    fn type_(&self) -> BufferType {
        BufferType::Misc
    }
    fn update(&self, _: &Region) {
        panic!("unexpected update");
    }
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
}

/// `ContextTestRenderbuffer`.
struct ContextTestRenderbuffer {
    base: RenderbufferBase,
}

impl Object for ContextTestRenderbuffer {}
hyperwm_utils::impl_castable!(ContextTestRenderbuffer: dyn IRenderbuffer);

impl IRenderbuffer for ContextTestRenderbuffer {
    fn renderbuffer_base(&self) -> &RenderbufferBase {
        &self.base
    }
    fn bind(&self) {
        panic!("unexpected bind");
    }
    fn unbind(&self) {
        panic!("unexpected unbind");
    }
}

/// The parent state of `ScopedDrawRestoresParentStateOnReturnAndException`.
fn parent_data() -> RenderData {
    let mut projection = Mat3x3::identity();
    projection.translate(&Vector2D::new(12.0, 34.0)).rotate(0.5);
    let mut data = RenderData {
        damage: region(1.0, 2.0, 30.0, 40.0),
        final_damage: region(5.0, 6.0, 70.0, 80.0),
        target_projection: projection,
        projection_type: RenderProjectionType::Fb,
        fb_size: Vector2D::new(800.0, 600.0),
        clip_box: CBox::new(7.0, 8.0, 90.0, 100.0),
        mouse_zoom_factor: 3.0,
        mouse_zoom_use_mouse: false,
        use_nearest_neighbor: true,
        block_screen_shader: true,
        primary_surface_uv_top_left: Vector2D::new(0.1, 0.2),
        primary_surface_uv_bottom_right: Vector2D::new(0.8, 0.9),
        transform_damage: false,
        no_simplify: true,
        rendering_transformed_source: true,
        ..RenderData::default()
    };
    data.render_modif.enabled = false;
    data.render_modif.modifs.push(RenderModif::Scale(2.0));
    data
}

#[test]
fn render_context_scoped_draw_restores_parent_state_on_return_and_exception() {
    let ctx = RenderContext::new();
    ctx.data.set(parent_data());
    let parent = ctx.data.get();

    for fail in [false, true] {
        let nested_draw = || {
            let _state = ctx.save_draw_state();
            ctx.data.set(RenderData::default());
            ctx.data.borrow_mut().damage = region(0.0, 0.0, 200.0, 100.0);
            let damage = ctx.data.borrow().damage.copy();
            ctx.data.borrow_mut().final_damage = damage;
            if fail {
                panic!("nested draw failed");
            }
        };
        if fail {
            assert!(catch_unwind(AssertUnwindSafe(nested_draw)).is_err());
        } else {
            nested_draw();
        }

        let data = ctx.data.borrow();
        assert_eq!(
            data.damage.get_extents(),
            parent.damage.copy().get_extents()
        );
        assert_eq!(
            data.final_damage.get_extents(),
            parent.final_damage.copy().get_extents()
        );
        assert_eq!(data.target_projection, parent.target_projection);
        assert_eq!(data.projection_type, parent.projection_type);
        assert_eq!(data.fb_size, parent.fb_size);
        assert_eq!(data.clip_box, parent.clip_box);
        assert_eq!(data.render_modif.enabled, parent.render_modif.enabled);
        assert_eq!(data.render_modif.modifs.len(), 1);
        assert_eq!(data.render_modif.modifs[0], RenderModif::Scale(2.0));
        assert_eq!(data.mouse_zoom_factor, parent.mouse_zoom_factor);
        assert_eq!(data.mouse_zoom_use_mouse, parent.mouse_zoom_use_mouse);
        assert_eq!(data.use_nearest_neighbor, parent.use_nearest_neighbor);
        assert_eq!(data.block_screen_shader, parent.block_screen_shader);
        assert_eq!(
            data.primary_surface_uv_top_left,
            parent.primary_surface_uv_top_left
        );
        assert_eq!(
            data.primary_surface_uv_bottom_right,
            parent.primary_surface_uv_bottom_right
        );
        assert_eq!(data.transform_damage, parent.transform_damage);
        assert_eq!(data.no_simplify, parent.no_simplify);
        assert_eq!(
            data.rendering_transformed_source,
            parent.rendering_transformed_source
        );
    }
}

#[test]
fn render_context_nested_draw_restores_state_before_fallback() {
    let ctx = RenderContext::new();
    let other = RenderContext::new();
    ctx.data.borrow_mut().damage = region(1.0, 2.0, 3.0, 4.0);
    ctx.data.borrow_mut().final_damage = region(5.0, 6.0, 7.0, 8.0);
    let nested_draw = || {
        let _state = ctx.save_draw_state();
        ctx.data.borrow_mut().damage = region(10.0, 20.0, 30.0, 40.0);
        ctx.data.borrow_mut().final_damage = region(50.0, 60.0, 70.0, 80.0);
        let try_offscreen = || {
            let _state = ctx.save_draw_state();
            ctx.data.set(RenderData::default());
            false
        };
        if try_offscreen() {
            return;
        }

        assert_eq!(
            ctx.data.borrow().damage.get_extents(),
            CBox::new(10.0, 20.0, 30.0, 40.0)
        );
        assert_eq!(
            ctx.data.borrow().final_damage.get_extents(),
            CBox::new(50.0, 60.0, 70.0, 80.0)
        );
        let _fallback = ctx.save_draw_state();
        let renderer = ContextElementRenderer::default();
        let parent = children_element(true);
        ctx.data.borrow_mut().mouse_zoom_factor = 3.0;
        draw_element(
            &renderer,
            &ctx,
            parent.downgrade(),
            &region(1.0, 2.0, 3.0, 4.0),
        );
        assert_eq!(renderer.draws.get(), 1);
    };
    nested_draw();
    assert_eq!(
        ctx.data.borrow().damage.get_extents(),
        CBox::new(1.0, 2.0, 3.0, 4.0)
    );
    assert_eq!(
        ctx.data.borrow().final_damage.get_extents(),
        CBox::new(5.0, 6.0, 7.0, 8.0)
    );
    assert!(ctx.data.borrow().clip_box.empty());
    assert_eq!(ctx.data.borrow().mouse_zoom_factor, 1.0);
    assert!(other.data.borrow().damage.empty());
    assert!(other.data.borrow().clip_box.empty());
}

#[test]
fn render_context_scoped_draw_retains_targets_and_session_routing() {
    let ctx = RenderContext::new();
    assert!(ctx.begin(Sp::null()));
    ctx.data.borrow_mut().current_fb = test_framebuffer();
    ctx.data.borrow_mut().main_fb = test_framebuffer();
    ctx.data.borrow_mut().out_fb = test_framebuffer();
    let current = ctx.data.borrow().current_fb.downgrade();
    let main = ctx.data.borrow().main_fb.downgrade();
    let out = ctx.data.borrow().out_fb.downgrade();
    let pass = make_unique(RenderPass::default());
    let _route = Renderer::redirect_pass(&ctx, pass.downgrade());
    let buffer: Sp<dyn IBuffer> = upcast!(make_shared(ContextTestBuffer::default()), dyn IBuffer);
    let renderbuffer: Sp<dyn IRenderbuffer> = upcast!(
        make_shared(ContextTestRenderbuffer {
            base: RenderbufferBase::new(buffer.clone(), 0),
        }),
        dyn IRenderbuffer
    );
    ctx.current_buffer.set(buffer.clone());
    ctx.current_renderbuffer.set(renderbuffer.clone());
    ctx.mode.set(RenderMode::ToBuffer);
    ctx.block_surface_feedback.set(true);
    ctx.rendering_snapshot.set(true);
    ctx.rendering_capture.set(true);
    ctx.swapchain_acquired.set(true);
    ctx.vk.set(BackendSessionState {
        fake_frame: true,
        offloaded_framebuffer: true,
        apply_final_shader: true,
    });
    {
        let _state = ctx.save_draw_state();
        ctx.data.set(RenderData::default());
        assert!(!current.expired());
        assert!(!main.expired());
        assert!(!out.expired());
        assert!(ctx.active());
        assert!(ctx.current_buffer.get() == buffer);
        assert!(ctx.current_renderbuffer.get() == renderbuffer);
        assert!(Renderer::current_pass(&ctx) == pass.downgrade());
        Renderer::add_pass_element(&ctx, metadata());
    }
    assert!(ctx.data.borrow().current_fb == current.lock());
    assert!(ctx.data.borrow().main_fb == main.lock());
    assert!(ctx.data.borrow().out_fb == out.lock());
    assert!(Renderer::current_pass(&ctx) == pass.downgrade());
    assert!(pass.single());
    assert!(ctx.current_buffer.get() == buffer);
    assert!(ctx.current_renderbuffer.get() == renderbuffer);
    assert!(ctx.active());
    assert_eq!(ctx.mode.get(), RenderMode::ToBuffer);
    assert!(ctx.block_surface_feedback.get());
    assert!(ctx.rendering_snapshot.get());
    assert!(ctx.rendering_capture.get());
    assert!(ctx.swapchain_acquired.get());
    assert!(ctx.vk.get().fake_frame);
    assert!(ctx.vk.get().offloaded_framebuffer);
    assert!(ctx.vk.get().apply_final_shader);
}

#[test]
fn render_context_scoped_draw_restores_inherited_backdrops_without_resetting_caches() {
    let ctx = RenderContext::new();
    ctx.backdrop_captures.push(BackdropCapture {
        scope: make_shared(BackdropScope::default()),
        framebuffer: test_framebuffer(),
    });
    let scope = ctx
        .backdrop_captures
        .with(|c| c.last().unwrap().scope.downgrade());
    let fb = ctx
        .backdrop_captures
        .with(|c| c.last().unwrap().framebuffer.downgrade());
    ctx.backdrop_captures.with_mut(|c| c.reserve(8));
    let capacity = ctx.backdrop_captures.with(|c| c.capacity());
    let empty_capture = || BackdropCapture {
        scope: Sp::null(),
        framebuffer: Sp::null(),
    };
    let nested_draw = || {
        let _state = ctx.save_draw_state();
        assert_eq!(ctx.backdrop_captures.len(), 1);
        assert!(
            ctx.backdrop_captures
                .with(|c| c.last().unwrap().framebuffer.clone())
                == fb.lock()
        );
        ctx.backdrop_captures.push(empty_capture());
        {
            let _inner = ctx.save_draw_state();
            ctx.backdrop_captures.push(empty_capture());
            let _ = ctx.backdrop_captures.pop();
            ctx.backdrop_captures.push(empty_capture());
        }
        assert_eq!(ctx.backdrop_captures.len(), 2);
        assert!(!scope.expired());
        assert!(!fb.expired());
        ctx.cm_settings_cache.push(Default::default());
        ctx.cm_settings_cache
            .with_mut(|c| c.last_mut().unwrap().src_desc_id = 42);
        panic!("unclosed nested backdrop");
    };
    assert!(catch_unwind(AssertUnwindSafe(nested_draw)).is_err());
    assert_eq!(ctx.backdrop_captures.len(), 1);
    assert!(!scope.expired());
    assert!(!fb.expired());
    assert!(
        ctx.backdrop_captures
            .with(|c| c.last().unwrap().scope.clone())
            == scope.lock()
    );
    assert!(
        ctx.backdrop_captures
            .with(|c| c.last().unwrap().framebuffer.clone())
            == fb.lock()
    );
    assert_eq!(ctx.backdrop_captures.with(|c| c.capacity()), capacity);
    assert_eq!(ctx.cm_settings_cache.len(), 1);
    assert_eq!(ctx.cm_settings_cache.with(|c| c[0].src_desc_id), 42);
}

#[test]
fn render_context_reset_releases_targets_and_pass_contents() {
    let context = RenderContext::new();
    assert!(context.begin(Sp::null()));

    let fb = test_framebuffer();
    let target = fb.downgrade();
    context.data.borrow_mut().current_fb = fb.clone();
    context.data.borrow_mut().main_fb = fb.clone();
    context.data.borrow_mut().out_fb = fb.clone();
    context.backdrop_captures.push(BackdropCapture {
        scope: Sp::null(),
        framebuffer: fb.clone(),
    });
    drop(fb);

    let scope = make_shared(BackdropScope::default());
    let pass_content = scope.downgrade();
    context.pass.add(upcast!(
        make_unique(BackdropScopePassElement::new(
            BackdropScopeAction::Begin,
            scope.clone()
        )),
        dyn IPassElement
    ));
    drop(scope);
    assert!(!target.expired());
    assert!(!pass_content.expired());

    context.reset();
    assert!(!context.active());
    assert!(target.expired());
    assert!(pass_content.expired());
    assert!(!context.data.borrow().current_fb.valid());
    assert!(!context.data.borrow().main_fb.valid());
    assert!(!context.data.borrow().out_fb.valid());
}

#[test]
fn render_context_rejected_begin_leaves_active_session_intact() {
    let context = RenderContext::new();
    let nested_pass = make_unique(RenderPass::default());
    assert!(context.begin(Sp::null()));
    context.mode.set(RenderMode::ToBuffer);
    context.current_pass.set(nested_pass.downgrade());
    context.data.borrow_mut().mouse_zoom_factor = 2.5;
    context.rendering_capture.set(true);
    context.data.borrow_mut().damage = region(10.0, 20.0, 30.0, 40.0);
    let fb = test_framebuffer();
    context.data.borrow_mut().current_fb = fb.clone();
    let scope = make_shared(BackdropScope::default());
    context.pass.add(upcast!(
        make_unique(BackdropScopePassElement::new(
            BackdropScopeAction::Begin,
            scope
        )),
        dyn IPassElement
    ));

    assert!(!context.begin(Sp::null()));
    assert!(context.active());
    assert_eq!(context.mode.get(), RenderMode::ToBuffer);
    assert!(context.current_pass.get() == nested_pass.downgrade());
    assert!(context.data.borrow().current_fb == fb);
    assert_eq!(context.data.borrow().mouse_zoom_factor, 2.5);
    assert!(context.rendering_capture.get());
    assert_eq!(
        context.data.borrow().damage.get_extents(),
        CBox::new(10.0, 20.0, 30.0, 40.0)
    );
    assert!(context.pass.single());
}

#[test]
fn render_context_reuse_resets_state_and_retains_scratch_capacity() {
    let context = RenderContext::new();
    context.cm_settings_cache.with_mut(|c| c.reserve(16));
    context.backdrop_captures.with_mut(|c| c.reserve(8));
    context.data.borrow_mut().render_modif.modifs.reserve(32);
    let cm_capacity = context.cm_settings_cache.with(|c| c.capacity());
    let backdrop_capacity = context.backdrop_captures.with(|c| c.capacity());
    let modif_capacity = context.data.borrow().render_modif.modifs.capacity();

    for mode in [
        RenderMode::FullFake,
        RenderMode::ToBuffer,
        RenderMode::ToBufferReadOnly,
        RenderMode::Normal,
    ] {
        assert!(context.begin(Sp::null()));
        context.mode.set(mode);
        context.current_pass.set(context.pass.downgrade());
        {
            let mut data = context.data.borrow_mut();
            data.mouse_zoom_factor = 3.0;
            data.mouse_zoom_use_mouse = false;
            data.use_nearest_neighbor = true;
            data.block_screen_shader = true;
            data.transform_damage = false;
            data.no_simplify = true;
            data.rendering_transformed_source = true;
            data.primary_surface_uv_top_left = Vector2D::new(0.0, 0.0);
            data.primary_surface_uv_bottom_right = Vector2D::new(1.0, 1.0);
            data.clip_box = CBox::new(1.0, 2.0, 3.0, 4.0);
            data.fb_size = Vector2D::new(100.0, 200.0);
            data.damage = region(0.0, 0.0, 100.0, 200.0);
            data.final_damage = data.damage.copy();
            data.render_modif.enabled = false;
            data.render_modif.modifs.push(RenderModif::Scale(2.0));
        }
        context.cm_settings_cache.push(Default::default());
        context.backdrop_captures.push(BackdropCapture {
            scope: Sp::null(),
            framebuffer: Sp::null(),
        });
        context.block_surface_feedback.set(true);
        context.rendering_snapshot.set(true);
        context.rendering_capture.set(true);
        context.swapchain_acquired.set(true);
        context.vk.set(BackendSessionState {
            fake_frame: true,
            offloaded_framebuffer: true,
            apply_final_shader: true,
        });

        context.reset();
        assert!(context.begin(Sp::null()));
        assert_eq!(context.mode.get(), RenderMode::Normal);
        assert!(context.current_pass.get().is_null());
        {
            let data = context.data.borrow();
            assert_eq!(data.mouse_zoom_factor, 1.0);
            assert!(data.mouse_zoom_use_mouse);
            assert!(!data.use_nearest_neighbor);
            assert!(!data.block_screen_shader);
            assert!(data.transform_damage);
            assert!(!data.no_simplify);
            assert!(!data.rendering_transformed_source);
            assert_eq!(data.primary_surface_uv_top_left, Vector2D::new(-1.0, -1.0));
            assert_eq!(
                data.primary_surface_uv_bottom_right,
                Vector2D::new(-1.0, -1.0)
            );
            assert_eq!(data.clip_box, CBox::default());
            assert_eq!(data.fb_size, Vector2D::new(-1.0, -1.0));
            assert!(data.damage.empty());
            assert!(data.final_damage.empty());
            assert!(data.render_modif.enabled);
            assert!(data.render_modif.modifs.is_empty());
        }
        assert!(context.cm_settings_cache.is_empty());
        assert!(context.backdrop_captures.is_empty());
        assert!(!context.block_surface_feedback.get());
        assert!(!context.rendering_snapshot.get());
        assert!(!context.rendering_capture.get());
        assert!(!context.swapchain_acquired.get());
        assert!(!context.vk.get().fake_frame);
        assert!(!context.vk.get().offloaded_framebuffer);
        assert!(!context.vk.get().apply_final_shader);
        assert_eq!(
            context.cm_settings_cache.with(|c| c.capacity()),
            cm_capacity
        );
        assert_eq!(
            context.backdrop_captures.with(|c| c.capacity()),
            backdrop_capacity
        );
        assert_eq!(
            context.data.borrow().render_modif.modifs.capacity(),
            modif_capacity
        );
        context.reset();
    }
}

#[test]
fn render_context_begin_discards_inactive_ambient_state() {
    let context = RenderContext::new();
    context.data.borrow_mut().current_fb = test_framebuffer();
    let stale_target = context.data.borrow().current_fb.downgrade();
    context.rendering_snapshot.set(true);
    context.rendering_capture.set(true);
    context.vk.borrow_mut().apply_final_shader = true;
    assert!(context.begin(Sp::null()));
    assert!(stale_target.expired());
    assert!(!context.rendering_snapshot.get());
    assert!(!context.rendering_capture.get());
    assert!(!context.vk.get().apply_final_shader);
}
