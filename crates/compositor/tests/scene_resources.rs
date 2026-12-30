// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// Every fixture test runs on a fresh fixture. A nested draw that fails is a
// closure that panics, caught with `catch_unwind`. A failure reported by the
// test framebuffer is a panic; the assertion message carries the trace.

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::helpers::cm::color_management::{
    PImageDescription, default_hdr_image_description, default_srgb_image_description,
};
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::framebuffer::{
    DEFAULT_ALLOC_FORMAT, FramebufferBase, IFramebuffer,
};
use hyperwm_compositor::render::scene_resources::{SceneBufferDescription, SceneResources};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_drm::{
    DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_XRGB8888,
    DRM_FORMAT_XRGB2101010,
};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;

/// Counters of the scene resources' allocations.
#[derive(Default)]
struct SceneResourceStats {
    allocated: Cell<i32>,
    destroyed: Cell<i32>,
    fail_allocation: Cell<bool>,
}

/// A scene resource texture that counts its allocations.
#[derive(Default)]
struct SceneResourceTexture {
    base: TextureBase,
}

impl Object for SceneResourceTexture {}
hyperwm_utils::impl_castable!(SceneResourceTexture: dyn ITexture);

impl ITexture for SceneResourceTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }
    fn update(&self, _: u32, _: *mut u8, _: u32, _: &Region) {}
}

fn texture() -> Sp<dyn ITexture> {
    upcast!(make_shared(SceneResourceTexture::default()), dyn ITexture)
}

/// A scene resource framebuffer that counts its allocations.
struct SceneResourceFramebuffer {
    base: FramebufferBase,
    stats: Rc<SceneResourceStats>,
}

impl Object for SceneResourceFramebuffer {
    fn destructor(&self) {
        self.stats.destroyed.set(self.stats.destroyed.get() + 1);
    }
}
hyperwm_utils::impl_castable!(SceneResourceFramebuffer: dyn IFramebuffer);

impl IFramebuffer for SceneResourceFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }
    fn release(&self) {
        self.base.fb_allocated.set(false);
        self.base.tex.reset();
        self.base.size.set(Vector2D::default());
    }
    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        panic!("Unexpected framebuffer readback");
    }
    fn bind(&self) {
        panic!("Unexpected framebuffer bind");
    }
    fn add_stencil(&self, texture: Sp<dyn ITexture>) {
        self.base.stencil_tex.set(texture);
    }
    fn internal_alloc(&self, _: i32, _: i32, _: DrmFormatCode) -> bool {
        self.stats.allocated.set(self.stats.allocated.get() + 1);
        if self.stats.fail_allocation.get() {
            return false;
        }
        self.base.tex.set(texture());
        true
    }
}

fn framebuffer(stats: &Rc<SceneResourceStats>) -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(SceneResourceFramebuffer {
            base: FramebufferBase::default(),
            stats: stats.clone(),
        }),
        dyn IFramebuffer
    )
}

/// The fixture of the scene resource tests.
struct SceneResourcesTest {
    stats: Rc<SceneResourceStats>,
    framebuffer: Sp<dyn IFramebuffer>,
    resources: Sp<SceneResources>,
}

impl SceneResourcesTest {
    fn new() -> SceneResourcesTest {
        let stats = Rc::new(SceneResourceStats::default());
        let framebuffer = framebuffer(&stats);
        let resources = make_shared(SceneResources::new_isolated(framebuffer.clone(), None));
        SceneResourcesTest {
            stats,
            framebuffer,
            resources,
        }
    }
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn null_desc() -> PImageDescription {
    PImageDescription::default()
}

#[test]
fn scene_resources_test_initial_and_prepared_contents_remain_invalid_until_completed() {
    let t = SceneResourcesTest::new();
    assert!(t.resources.isolated());
    assert!(t.resources.buffer_description().is_none());
    assert!(t.resources.blur_framebuffer() == t.framebuffer);
    assert!(t.resources.blur_dirty());
    assert!(!t.resources.blur_queued());
    assert!(!t.resources.blur_texture().valid());
    assert!(!t.resources.can_precompute_blur());
    assert_eq!(t.stats.allocated.get(), 0);

    assert!(t.resources.prepare(
        &v(100.0, 200.0),
        DRM_FORMAT_ARGB8888,
        default_srgb_image_description()
    ));
    assert!(t.framebuffer.get_texture().valid());
    assert!(t.resources.can_precompute_blur());
    assert!(!t.resources.blur_texture().valid());
    assert!(t.resources.blur_dirty());
    assert!(t.framebuffer.image_description() == default_srgb_image_description());

    t.resources.set_blur_queued(true);
    assert!(t.resources.blur_queued());
    assert!(!t.resources.blur_texture().valid());
    t.resources.complete_pre_blur();
    assert!(t.resources.blur_texture() == t.framebuffer.get_texture());
    assert!(!t.resources.blur_dirty());
    assert!(!t.resources.blur_queued());
    assert!(t.resources.can_precompute_blur());
}

#[test]
fn scene_resources_test_explicit_descriptor_overrides_monitor_defaults_across_preparations() {
    let t = SceneResourcesTest::new();
    let descriptor = SceneBufferDescription {
        format: DRM_FORMAT_ARGB8888,
        image_description: default_srgb_image_description(),
    };
    let resources = SceneResources::new_isolated(t.framebuffer.clone(), Some(descriptor.clone()));
    assert!(resources.buffer_description().is_some());
    assert_eq!(
        resources.buffer_description().as_ref().unwrap().format,
        descriptor.format
    );
    assert!(
        resources
            .buffer_description()
            .as_ref()
            .unwrap()
            .image_description
            == descriptor.image_description
    );

    for format in [DRM_FORMAT_XRGB2101010, DRM_FORMAT_ABGR16161616F] {
        assert!(resources.prepare(&v(100.0, 200.0), format, default_hdr_image_description()));
        assert_eq!(
            t.framebuffer.framebuffer_base().drm_format.get(),
            descriptor.format
        );
        assert!(t.framebuffer.image_description() == descriptor.image_description);
        assert!(resources.blur_dirty());
        assert!(!resources.blur_texture().valid());
        resources.complete_pre_blur();
        assert!(resources.blur_texture().valid());
        assert!(
            resources
                .blur_texture()
                .texture_base()
                .image_description
                .get()
                == descriptor.image_description
        );
    }
    assert_eq!(t.stats.allocated.get(), 1);
}

#[test]
fn scene_resources_test_invalid_explicit_descriptor_does_not_fall_back_or_allocate() {
    let t = SceneResourcesTest::new();
    for descriptor in [
        SceneBufferDescription {
            format: DRM_FORMAT_INVALID,
            image_description: default_srgb_image_description(),
        },
        SceneBufferDescription {
            format: u32::MAX,
            image_description: default_srgb_image_description(),
        },
        SceneBufferDescription {
            format: DRM_FORMAT_ARGB8888,
            image_description: null_desc(),
        },
    ] {
        let resources = SceneResources::new_isolated(t.framebuffer.clone(), Some(descriptor));
        assert!(!resources.prepare(
            &v(100.0, 200.0),
            DRM_FORMAT_XRGB8888,
            default_hdr_image_description()
        ));
        assert!(!resources.can_precompute_blur());
        resources.complete_pre_blur();
        assert!(!resources.blur_texture().valid());
        assert!(resources.blur_dirty());
    }
    assert_eq!(t.stats.allocated.get(), 0);
}

#[test]
fn scene_resources_test_explicit_descriptor_survives_failed_preparation_without_exposing_old_pixels()
 {
    let t = SceneResourcesTest::new();
    let descriptor = SceneBufferDescription {
        format: DRM_FORMAT_ARGB8888,
        image_description: default_srgb_image_description(),
    };
    let resources = SceneResources::new_isolated(t.framebuffer.clone(), Some(descriptor.clone()));
    assert!(resources.prepare(&v(100.0, 200.0), DRM_FORMAT_XRGB8888, null_desc()));
    resources.complete_pre_blur();
    assert!(!resources.prepare(&v(0.0, 200.0), DRM_FORMAT_XRGB8888, null_desc()));
    assert_eq!(t.stats.allocated.get(), 1);
    assert!(!resources.can_precompute_blur());
    assert!(!resources.blur_texture().valid());

    t.stats.fail_allocation.set(true);
    assert!(!resources.prepare(&v(200.0, 100.0), DRM_FORMAT_XRGB8888, null_desc()));
    assert!(!resources.can_precompute_blur());
    resources.complete_pre_blur();
    assert!(!resources.blur_texture().valid());
    assert!(
        resources
            .buffer_description()
            .as_ref()
            .unwrap()
            .image_description
            == descriptor.image_description
    );

    t.stats.fail_allocation.set(false);
    assert!(resources.prepare(&v(200.0, 100.0), DRM_FORMAT_XRGB8888, null_desc()));
    assert_eq!(
        t.framebuffer.framebuffer_base().drm_format.get(),
        descriptor.format
    );
    assert!(t.framebuffer.image_description() == descriptor.image_description);
    assert!(!resources.blur_texture().valid());
    resources.complete_pre_blur();
    assert!(resources.blur_texture().valid());
}

#[test]
fn scene_resources_test_identical_descriptors_do_not_share_pixels_or_flags() {
    let t = SceneResourcesTest::new();
    let other_framebuffer = framebuffer(&t.stats);
    let other = SceneResources::new_isolated(other_framebuffer.clone(), None);
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    assert!(other.prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc()));
    assert_eq!(t.stats.allocated.get(), 2);
    assert!(t.resources.blur_framebuffer() != other.blur_framebuffer());
    assert!(t.framebuffer.get_texture() != other_framebuffer.get_texture());

    t.resources.set_blur_queued(true);
    assert!(!other.blur_queued());
    other.set_blur_queued(true);
    t.resources.complete_pre_blur();
    assert!(t.resources.blur_texture().valid());
    assert!(!other.blur_texture().valid());
    assert!(other.blur_dirty());
    assert!(other.blur_queued());

    other.complete_pre_blur();
    assert!(other.blur_texture().valid());
    t.resources.set_blur_dirty(true);
    assert!(!t.resources.blur_texture().valid());
    assert!(other.blur_texture() == other_framebuffer.get_texture());
    assert!(!other.blur_dirty());
    assert!(!other.blur_queued());
}

#[test]
fn scene_resources_test_next_prepare_reuses_allocation_but_requires_new_contents() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.complete_pre_blur();
    let texture = t.resources.blur_texture();
    assert!(texture.valid());
    t.resources.set_blur_queued(true);

    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    assert_eq!(t.stats.allocated.get(), 1);
    assert!(t.framebuffer.get_texture() == texture);
    assert!(!t.resources.blur_texture().valid());
    assert!(t.resources.blur_dirty());
    assert!(!t.resources.blur_queued());

    t.resources.set_blur_dirty(false);
    assert!(!t.resources.blur_texture().valid());
    t.resources.complete_pre_blur();
    assert!(t.resources.blur_texture() == texture);
}

#[test]
fn scene_resources_test_dirtying_completed_contents_requires_another_completion() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.complete_pre_blur();
    let texture = t.resources.blur_texture();
    assert!(texture.valid());
    t.resources.set_blur_dirty(true);
    assert!(t.resources.blur_dirty());
    assert!(!t.resources.blur_texture().valid());
    t.resources.set_blur_dirty(false);
    assert!(!t.resources.blur_texture().valid());
    t.resources.complete_pre_blur();
    assert!(t.resources.blur_texture() == texture);
    assert_eq!(t.stats.allocated.get(), 1);
}

#[test]
fn scene_resources_test_size_format_and_description_changes_invalidate_contents() {
    let t = SceneResourcesTest::new();
    let descriptors = [
        (
            v(100.0, 200.0),
            DRM_FORMAT_ARGB8888,
            default_srgb_image_description(),
            1,
        ),
        (
            v(200.0, 100.0),
            DRM_FORMAT_ARGB8888,
            default_srgb_image_description(),
            2,
        ),
        (
            v(200.0, 100.0),
            DRM_FORMAT_XRGB2101010,
            default_srgb_image_description(),
            3,
        ),
        (
            v(200.0, 100.0),
            DRM_FORMAT_XRGB2101010,
            default_hdr_image_description(),
            3,
        ),
        (v(200.0, 100.0), DRM_FORMAT_XRGB2101010, null_desc(), 3),
    ];
    for (size, format, description, allocations) in descriptors {
        t.resources.set_blur_queued(true);
        assert!(
            t.resources.prepare(&size, format, description.clone()),
            "{allocations}"
        );
        assert!(!t.resources.blur_texture().valid(), "{allocations}");
        assert!(t.resources.blur_dirty(), "{allocations}");
        assert!(!t.resources.blur_queued(), "{allocations}");
        assert_eq!(
            t.framebuffer.framebuffer_base().size.get(),
            size,
            "{allocations}"
        );
        assert_eq!(
            t.framebuffer.framebuffer_base().drm_format.get(),
            format,
            "{allocations}"
        );
        assert!(
            t.framebuffer.image_description() == description,
            "{allocations}"
        );
        assert_eq!(t.stats.allocated.get(), allocations);
        t.resources.complete_pre_blur();
        assert!(
            t.resources.blur_texture() == t.framebuffer.get_texture(),
            "{allocations}"
        );
        assert!(t.resources.blur_texture().valid(), "{allocations}");
        assert!(
            t.resources
                .blur_texture()
                .texture_base()
                .image_description
                .get()
                == description,
            "{allocations}"
        );
    }
}

#[test]
fn scene_resources_test_failed_allocation_hides_previous_contents_and_can_recover() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.complete_pre_blur();
    let previous = t.resources.blur_texture();
    assert!(previous.valid());
    t.resources.set_blur_queued(true);
    t.stats.fail_allocation.set(true);

    assert!(
        !t.resources
            .prepare(&v(200.0, 100.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    assert!(!t.resources.can_precompute_blur());
    assert!(!t.resources.blur_texture().valid());
    assert!(t.resources.blur_dirty());
    assert!(!t.resources.blur_queued());
    assert!(!t.framebuffer.is_allocated());
    t.resources.complete_pre_blur();
    assert!(!t.resources.blur_texture().valid());
    assert!(t.resources.blur_dirty());

    t.stats.fail_allocation.set(false);
    assert!(
        t.resources
            .prepare(&v(200.0, 100.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    assert!(t.resources.can_precompute_blur());
    assert!(!t.resources.blur_texture().valid());
    t.resources.complete_pre_blur();
    assert!(t.resources.blur_texture().valid());
    assert!(t.resources.blur_texture() != previous);
    assert_eq!(t.stats.allocated.get(), 3);
}

#[test]
fn scene_resources_test_invalid_dimensions_hide_previous_contents_without_allocation() {
    let t = SceneResourcesTest::new();
    let int_max_plus_one = i32::MAX as f64 + 1.0;
    for size in [
        v(0.0, 200.0),
        v(100.0, 0.0),
        v(-1.0, 200.0),
        v(100.0, -1.0),
        v(0.5, 200.0),
        v(100.0, 0.5),
        v(100.5, 200.0),
        v(100.0, 200.5),
        v(f64::NAN, 200.0),
        v(100.0, f64::NAN),
        v(f64::INFINITY, 200.0),
        v(100.0, f64::INFINITY),
        v(f64::NEG_INFINITY, 200.0),
        v(100.0, f64::NEG_INFINITY),
        v(int_max_plus_one, 200.0),
        v(100.0, int_max_plus_one),
        v(f64::MAX, 200.0),
        v(100.0, f64::MAX),
    ] {
        let trace = format!("{}x{}", size.x, size.y);
        assert!(
            t.resources
                .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc()),
            "{trace}"
        );
        t.resources.complete_pre_blur();
        let previous = t.resources.blur_texture();
        assert!(previous.valid(), "{trace}");
        t.resources.set_blur_queued(true);

        assert!(
            !t.resources.prepare(&size, DRM_FORMAT_ARGB8888, null_desc()),
            "{trace}"
        );
        assert!(!t.resources.can_precompute_blur(), "{trace}");
        assert!(!t.resources.blur_texture().valid(), "{trace}");
        assert!(t.resources.blur_dirty(), "{trace}");
        assert!(!t.resources.blur_queued(), "{trace}");
        assert_eq!(t.stats.allocated.get(), 1, "{trace}");
        assert!(t.framebuffer.get_texture() == previous, "{trace}");
        t.resources.complete_pre_blur();
        assert!(!t.resources.blur_texture().valid(), "{trace}");
        assert!(t.resources.blur_dirty(), "{trace}");
        t.resources.set_blur_dirty(false);
        assert!(!t.resources.blur_texture().valid(), "{trace}");
    }
}

#[test]
fn scene_resources_missing_isolated_framebuffer_never_exposes_contents() {
    let resources = SceneResources::new_isolated(Sp::null(), None);
    assert!(resources.isolated());
    assert!(!resources.blur_framebuffer().valid());
    assert!(!resources.prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc()));
    assert!(!resources.can_precompute_blur());
    assert!(resources.blur_dirty());
    resources.complete_pre_blur();
    assert!(!resources.blur_texture().valid());
    assert!(resources.blur_dirty());
}

#[test]
fn scene_resources_test_isolated_work_buffer_detaches_mirror_without_changing_private_blur_cache() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.complete_pre_blur();
    t.resources.set_blur_queued(true);
    let cache_texture = t.resources.blur_texture();
    let work = framebuffer(&t.stats);
    assert!(work.alloc(100, 200, DEFAULT_ALLOC_FORMAT));
    let mirror = texture();
    work.enable_mirror(mirror.clone());
    assert!(work.get_mirror_texture() == mirror);
    let allocations = t.stats.allocated.get();

    assert!(t.resources.prepare_work_buffer(work.clone()) == work);
    assert!(work.is_allocated());
    assert!(!work.get_mirror_texture().valid());
    assert_eq!(t.stats.allocated.get(), allocations + 1);
    assert!(t.resources.prepare_work_buffer(work.clone()) == work);
    assert_eq!(t.stats.allocated.get(), allocations + 1);
    assert!(t.resources.blur_framebuffer() == t.framebuffer);
    assert!(t.resources.blur_texture() == cache_texture);
    assert!(t.resources.can_precompute_blur());
    assert!(!t.resources.blur_dirty());
    assert!(t.resources.blur_queued());
}

#[test]
fn scene_resources_test_monitor_work_buffer_keeps_mirror_without_reallocation() {
    let t = SceneResourcesTest::new();
    let monitor_resources = SceneResources::new_monitor(Wp::null());
    let work = framebuffer(&t.stats);
    assert!(work.alloc(100, 200, DEFAULT_ALLOC_FORMAT));
    let mirror = texture();
    work.enable_mirror(mirror.clone());
    let texture = work.get_texture();
    let allocations = t.stats.allocated.get();

    assert!(monitor_resources.prepare_work_buffer(work.clone()) == work);
    assert!(work.get_mirror_texture() == mirror);
    assert!(work.get_texture() == texture);
    assert_eq!(t.stats.allocated.get(), allocations);
}

#[test]
fn scene_resources_test_failed_mirror_detachment_returns_no_usable_work_buffer() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.complete_pre_blur();
    let cache_texture = t.resources.blur_texture();
    let work = framebuffer(&t.stats);
    assert!(work.alloc(100, 200, DEFAULT_ALLOC_FORMAT));
    work.enable_mirror(texture());
    let allocations = t.stats.allocated.get();
    t.stats.fail_allocation.set(true);

    assert!(!t.resources.prepare_work_buffer(work.clone()).valid());
    assert!(!work.get_mirror_texture().valid());
    assert!(!work.is_allocated());
    assert_eq!(t.stats.allocated.get(), allocations + 1);
    assert!(!t.resources.prepare_work_buffer(work.clone()).valid());
    assert_eq!(t.stats.allocated.get(), allocations + 1);
    assert!(t.resources.blur_texture() == cache_texture);
    assert!(t.resources.can_precompute_blur());
    assert!(!t.resources.blur_dirty());
}

#[test]
fn scene_resources_test_null_and_unallocated_work_buffers_stay_unusable() {
    let t = SceneResourcesTest::new();
    let work = framebuffer(&t.stats);
    for resources in [
        t.resources.clone(),
        make_shared(SceneResources::new_monitor(Wp::null())),
    ] {
        assert!(!resources.prepare_work_buffer(Sp::null()).valid());
        assert!(!resources.prepare_work_buffer(work.clone()).valid());
    }
    assert_eq!(t.stats.allocated.get(), 0);
    assert!(!work.is_allocated());
    assert!(!t.resources.can_precompute_blur());
    assert!(t.resources.blur_dirty());
    assert!(!t.resources.blur_queued());
}

#[test]
fn scene_resources_test_context_reset_preserves_externally_owned_resources() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.complete_pre_blur();
    let texture = t.resources.blur_texture();
    assert!(texture.valid());
    let context = RenderContext::new();
    assert!(context.begin(t.resources.clone()));
    assert!(context.scene_resources() == t.resources);
    context.reset();
    assert!(!context.active());
    assert!(!context.scene_resources().valid());
    assert!(!context.read_only_effects());
    assert!(t.resources.blur_texture() == texture);
    assert!(!t.resources.blur_dirty());
    assert_eq!(t.stats.destroyed.get(), 0);

    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    assert!(context.begin(t.resources.clone()));
    assert!(context.scene_resources() == t.resources);
    assert!(!context.scene_resources().blur_texture().valid());
    assert!(t.framebuffer.get_texture() == texture);
    assert_eq!(t.stats.allocated.get(), 1);
}

#[test]
fn scene_resources_test_context_retains_owner_until_reset_or_destruction() {
    let SceneResourcesTest {
        stats,
        framebuffer: fb,
        resources,
    } = SceneResourcesTest::new();
    let mut owner = resources.downgrade();
    let mut weak_framebuffer = fb.downgrade();
    {
        let context = RenderContext::new();
        assert!(context.begin(resources.clone()));
        drop(resources);
        drop(fb);
        assert!(!owner.expired());
        assert!(!weak_framebuffer.expired());
        context.reset();
        assert!(owner.expired());
        assert!(weak_framebuffer.expired());
        assert_eq!(stats.destroyed.get(), 1);

        assert!(context.begin(make_shared(SceneResources::new_isolated(
            framebuffer(&stats),
            None
        ))));
        owner = context.scene_resources().downgrade();
        weak_framebuffer = context.scene_resources().blur_framebuffer().downgrade();
    }
    assert!(owner.expired());
    assert!(weak_framebuffer.expired());
    assert_eq!(stats.destroyed.get(), 2);
}

#[test]
fn scene_resources_test_isolated_frame_time_is_stable_and_rejected_begin_keeps_selection() {
    let t = SceneResourcesTest::new();
    let context = RenderContext::new();
    let before = steady_now();
    assert!(context.begin(t.resources.clone()));
    let frame_time = context.effect_time();
    assert!(frame_time >= before);
    assert!(frame_time <= steady_now());
    assert!(context.read_only_effects());
    std::thread::sleep(Duration::from_millis(1));
    assert_eq!(context.effect_time(), frame_time);

    let other = make_shared(SceneResources::new_isolated(framebuffer(&t.stats), None));
    assert!(!context.begin(other.clone()));
    assert!(!context.begin(Sp::null()));
    assert!(context.active());
    assert!(context.scene_resources() == t.resources);
    assert!(context.read_only_effects());
    assert_eq!(context.effect_time(), frame_time);

    context.reset();
    let next_frame = steady_now();
    assert!(context.begin(other.clone()));
    assert!(context.scene_resources() == other);
    assert!(context.effect_time() >= next_frame);
    assert!(context.effect_time() > frame_time);
    assert!(context.effect_time() <= steady_now());
}

#[test]
fn scene_resources_test_nested_draw_state_keeps_owner_routing_and_frame_time() {
    let t = SceneResourcesTest::new();
    let context = RenderContext::new();
    let other = RenderContext::new();
    assert!(context.begin(t.resources.clone()));
    let other_resources = make_shared(SceneResources::new_isolated(framebuffer(&t.stats), None));
    assert!(other.begin(other_resources.clone()));
    let frame_time = context.effect_time();
    context.data.borrow_mut().fb_size = v(100.0, 200.0);
    {
        let _outer = context.save_draw_state();
        context.data.set(Default::default());
        context.data.borrow_mut().fb_size = v(300.0, 400.0);
        {
            let _inner = context.save_draw_state();
            context.data.set(Default::default());
            assert!(context.scene_resources() == t.resources);
            assert_eq!(context.effect_time(), frame_time);
            assert!(context.read_only_effects());
            context.scene_resources().set_blur_queued(true);
            assert!(!other.scene_resources().blur_queued());
        }
        assert_eq!(context.data.borrow().fb_size, v(300.0, 400.0));
        assert!(context.scene_resources() == t.resources);
        assert_eq!(context.effect_time(), frame_time);
    }
    assert_eq!(context.data.borrow().fb_size, v(100.0, 200.0));
    assert!(context.scene_resources() == t.resources);
    assert_eq!(context.effect_time(), frame_time);
    assert!(context.active());
    assert!(context.read_only_effects());
    assert!(other.scene_resources() == other_resources);
}

#[test]
fn scene_resources_test_nested_draw_scopes_restore_queue_but_keep_completed_contents() {
    let t = SceneResourcesTest::new();
    for queued in [false, true] {
        assert!(
            t.resources
                .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc()),
            "{queued}"
        );
        t.resources.set_blur_queued(queued);
        let context = RenderContext::new();
        assert!(context.begin(t.resources.clone()));
        {
            let _outer = context.save_draw_state();
            t.resources.set_blur_queued(!queued);
            {
                let _inner = context.save_draw_state();
                t.resources.complete_pre_blur();
                assert!(!t.resources.blur_queued(), "{queued}");
                assert!(!t.resources.blur_dirty(), "{queued}");
                assert!(
                    t.resources.blur_texture() == t.framebuffer.get_texture(),
                    "{queued}"
                );
            }
            assert_eq!(t.resources.blur_queued(), !queued);
            assert!(!t.resources.blur_dirty(), "{queued}");
            assert!(
                t.resources.blur_texture() == t.framebuffer.get_texture(),
                "{queued}"
            );
        }
        assert_eq!(t.resources.blur_queued(), queued);
        assert!(!t.resources.blur_dirty(), "{queued}");
        assert!(
            t.resources.blur_texture() == t.framebuffer.get_texture(),
            "{queued}"
        );
    }
}

#[test]
fn scene_resources_test_exception_unwinds_queues_without_rolling_back_completion_or_invalidation() {
    let t = SceneResourcesTest::new();
    assert!(
        t.resources
            .prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc())
    );
    t.resources.set_blur_queued(true);
    let context = RenderContext::new();
    assert!(context.begin(t.resources.clone()));
    let result = catch_unwind(AssertUnwindSafe(|| {
        let _outer = context.save_draw_state();
        t.resources.set_blur_queued(false);
        let inner = catch_unwind(AssertUnwindSafe(|| {
            let _inner = context.save_draw_state();
            t.resources.complete_pre_blur();
            t.resources.set_blur_queued(true);
            panic!("Injected nested draw exception");
        }));
        assert!(inner.is_err());
        assert!(!t.resources.blur_queued());
        assert!(!t.resources.blur_dirty());
        assert!(t.resources.blur_texture() == t.framebuffer.get_texture());
        std::panic::resume_unwind(inner.unwrap_err());
    }));
    assert!(result.is_err());
    assert!(t.resources.blur_queued());
    assert!(!t.resources.blur_dirty());
    assert!(t.resources.blur_texture() == t.framebuffer.get_texture());

    let result = catch_unwind(AssertUnwindSafe(|| {
        let _scope = context.save_draw_state();
        t.resources.set_blur_queued(false);
        t.resources.set_blur_dirty(true);
        panic!("Injected invalidating draw exception");
    }));
    assert!(result.is_err());
    assert!(t.resources.blur_queued());
    assert!(t.resources.blur_dirty());
    assert!(!t.resources.blur_texture().valid());
    assert!(t.resources.can_precompute_blur());
}

#[test]
fn scene_resources_default_context_uses_live_effect_policy() {
    let context = RenderContext::new();
    assert!(!context.scene_resources().valid());
    assert!(!context.read_only_effects());
    assert!(context.begin(Sp::null()));
    assert!(!context.scene_resources().valid());
    assert!(!context.read_only_effects());
    let initial = context.effect_time();
    std::thread::sleep(Duration::from_millis(1));
    let before = steady_now();
    let current = context.effect_time();
    assert!(current > initial);
    assert!(current >= before);
    assert!(current <= steady_now());
}

#[test]
fn scene_resources_null_monitor_adapter_remains_non_isolated() {
    let resources = make_shared(SceneResources::new_monitor(Wp::null()));
    assert!(!resources.isolated());
    assert!(resources.buffer_description().is_none());
    assert!(!resources.prepare(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, null_desc()));
    assert!(!resources.blur_framebuffer().valid());
    assert!(!resources.blur_texture().valid());
    resources.set_blur_dirty(true);
    resources.set_blur_queued(true);
    assert!(!resources.blur_dirty());
    assert!(!resources.blur_queued());
    resources.complete_pre_blur();
    assert!(!resources.isolated());
    assert!(!resources.blur_framebuffer().valid());
    assert!(!resources.blur_texture().valid());

    let context = RenderContext::new();
    assert!(context.begin(resources.clone()));
    assert!(context.scene_resources() == resources);
    assert!(!context.read_only_effects());
}
