// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section 7.
//
// Test names are `blur_material_access_<name>`; a failure in the test doubles is a panic; `float_eq` compares within four units in the last place.
// The test double implements `IVkBlurMaterial`; the texture interface has no `set_tex_parameter` (samplers belong to draws), so the double cannot be asked for it.
// `alloc(32, 32)` uses the default format, DRM_FORMAT_ARGB8888.

use std::cell::Cell;

use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::blur::provider::{BlurContext, BlurType};
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::scene_resources::SceneResources;
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_compositor::render::types::RenderData;
use hyperwm_compositor::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, IVkBlurMaterial, material_texture,
};
use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;

fn float_eq(a: f32, b: f32) -> bool {
    a == b || (a - b).abs() <= 4.0 * f32::EPSILON * a.abs().max(b.abs())
}

/// `AccessTestMaterial`.
#[derive(Default)]
struct AccessTestMaterial {
    prepare_calls: Cell<i32>,
    strength: Cell<f32>,
}

impl Object for AccessTestMaterial {}
hyperwm_utils::impl_castable!(AccessTestMaterial: dyn IVkBlurMaterial);

impl IVkBlurMaterial for AccessTestMaterial {
    fn type_(&self) -> BlurType {
        BlurType::DualKawase
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements::default()
    }

    fn prepare(&self, ctx: &RenderContext, context: &BlurMaterialContext<'_>) {
        assert!(!ctx.read_only_effects());
        self.prepare_calls.set(self.prepare_calls.get() + 1);
        self.strength.set(context.strength);
    }
}

/// `AccessTestTexture`.
struct AccessTestTexture {
    base: TextureBase,
    valid: Cell<bool>,
}

impl Default for AccessTestTexture {
    fn default() -> Self {
        AccessTestTexture {
            base: TextureBase::default(),
            valid: Cell::new(true),
        }
    }
}

impl Object for AccessTestTexture {}
hyperwm_utils::impl_castable!(AccessTestTexture: dyn ITexture);

impl ITexture for AccessTestTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }
    fn ok(&self) -> bool {
        self.valid.get()
    }
    fn allocate(&self, _: &Vector2D, _: u32) {
        panic!("Texture lookup must not allocate");
    }
    fn update(&self, _: u32, _: *mut u8, _: u32, _: &Region) {
        panic!("Texture lookup must not update contents");
    }
    fn bind(&self) {
        panic!("Texture lookup must not bind");
    }
}

/// `AccessTestFramebuffer`.
struct AccessTestFramebuffer {
    base: FramebufferBase,
    attachment: Sp<dyn ITexture>,
}

impl AccessTestFramebuffer {
    fn new(texture: Sp<dyn ITexture>) -> AccessTestFramebuffer {
        let base = FramebufferBase::default();
        base.tex.set(texture.clone());
        AccessTestFramebuffer {
            base,
            attachment: texture,
        }
    }
}

impl Object for AccessTestFramebuffer {}
hyperwm_utils::impl_castable!(AccessTestFramebuffer: dyn IFramebuffer);

impl IFramebuffer for AccessTestFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {
        self.base.fb_allocated.set(false);
        self.base.tex.reset();
        self.base.size.set(Vector2D::default());
    }
    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        panic!("Texture lookup must not read back");
    }
    fn bind(&self) {
        panic!("Texture lookup must not bind");
    }
    fn add_stencil(&self, _: Sp<dyn ITexture>) {
        panic!("Texture lookup must not change attachments");
    }
    fn internal_alloc(&self, _: i32, _: i32, _: DrmFormatCode) -> bool {
        self.base.tex.set(self.attachment.clone());
        true
    }
}

fn texture() -> Sp<AccessTestTexture> {
    make_shared(AccessTestTexture::default())
}

fn framebuffer(texture: Sp<dyn ITexture>) -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(AccessTestFramebuffer::new(texture)),
        dyn IFramebuffer
    )
}

#[test]
fn blur_material_access_monitor_preparation_still_dispatches_virtual_prepare() {
    let material = AccessTestMaterial::default();
    let ctx = RenderContext::new();
    let blur_context = BlurContext::default();
    let damage = Region::default();
    let context = BlurMaterialContext {
        blur_context: &blur_context,
        output_damage: &damage,
        strength: 0.5,
    };

    assert!(ctx.begin(Sp::null()));
    material.prepare_for_frame(&ctx, &context);
    assert_eq!(material.prepare_calls.get(), 1);
    assert!(float_eq(material.strength.get(), context.strength));

    ctx.reset();
    assert!(ctx.begin(make_shared(SceneResources::new_monitor(Wp::null()))));
    material.prepare_for_frame(&ctx, &context);
    assert_eq!(material.prepare_calls.get(), 2);
}

#[test]
fn blur_material_access_isolated_preparation_stays_read_only_across_nested_draws_and_rejected_begin()
 {
    let material = AccessTestMaterial::default();
    let ctx = RenderContext::new();
    let resources = make_shared(SceneResources::new_isolated(Sp::null(), None));
    let blur_context = BlurContext::default();
    let damage = Region::default();
    let context = BlurMaterialContext {
        blur_context: &blur_context,
        output_damage: &damage,
        strength: 1.0,
    };

    assert!(ctx.begin(resources.clone()));
    let frame_time = ctx.effect_time();
    material.prepare_for_frame(&ctx, &context);
    {
        let _outer = ctx.save_draw_state();
        *ctx.data.borrow_mut() = RenderData::default();
        ctx.data.borrow_mut().fb_size = Vector2D::new(100.0, 200.0);
        material.prepare_for_frame(&ctx, &context);
        {
            let _inner = ctx.save_draw_state();
            *ctx.data.borrow_mut() = RenderData::default();
            assert!(!ctx.begin(Sp::null()));
            assert!(!ctx.begin(make_shared(SceneResources::new_monitor(Wp::null()))));
            material.prepare_for_frame(&ctx, &context);
            assert_eq!(material.prepare_calls.get(), 0);
            assert_eq!(ctx.effect_time(), frame_time);
            assert!(ctx.scene_resources() == resources);
        }
        assert_eq!(ctx.data.borrow().fb_size, Vector2D::new(100.0, 200.0));
        material.prepare_for_frame(&ctx, &context);
        assert_eq!(ctx.effect_time(), frame_time);
    }
    material.prepare_for_frame(&ctx, &context);
    assert_eq!(material.prepare_calls.get(), 0);
    assert!(ctx.read_only_effects());
    assert_eq!(ctx.effect_time(), frame_time);

    ctx.reset();
    assert!(ctx.begin(Sp::null()));
    material.prepare_for_frame(&ctx, &context);
    assert_eq!(material.prepare_calls.get(), 1);
}

#[test]
fn blur_material_access_missing_unallocated_and_released_framebuffers_have_no_material_texture() {
    assert!(!material_texture(&Sp::null()).valid());

    let texture = texture();
    let texture_dyn: Sp<dyn ITexture> = upcast!(texture.clone(), dyn ITexture);
    let framebuffer = framebuffer(texture_dyn.clone());
    assert!(framebuffer.get_texture() == texture_dyn);
    assert!(!material_texture(&framebuffer).valid());

    assert!(framebuffer.alloc(32, 32, DRM_FORMAT_ARGB8888));
    assert!(material_texture(&framebuffer) == texture_dyn);
    framebuffer.release();
    assert!(!material_texture(&framebuffer).valid());
    assert!(texture.ok());
}

#[test]
fn blur_material_access_missing_and_invalid_textures_are_omitted_without_changing_state() {
    let missing = framebuffer(Sp::null());
    assert!(missing.alloc(32, 32, DRM_FORMAT_ARGB8888));
    assert!(!material_texture(&missing).valid());
    assert!(!missing.get_texture().valid());

    let texture = texture();
    let texture_dyn: Sp<dyn ITexture> = upcast!(texture.clone(), dyn ITexture);
    let framebuffer = framebuffer(texture_dyn.clone());
    assert!(framebuffer.alloc(32, 32, DRM_FORMAT_ARGB8888));
    texture.valid.set(false);
    assert!(!material_texture(&framebuffer).valid());
    assert!(framebuffer.is_allocated());
    assert!(framebuffer.get_texture() == texture_dyn);
    assert!(!texture.valid.get());

    texture.valid.set(true);
    assert!(material_texture(&framebuffer) == texture_dyn);
    assert!(material_texture(&framebuffer) == texture_dyn);
    assert_eq!(
        framebuffer.framebuffer_base().size.get(),
        Vector2D::new(32.0, 32.0)
    );
}
