// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Every test runs on a fresh `Fixture` (a private display's event loop with its
// manager as the event loop manager global); every test thread starts with empty
// globals. The pool's `#[doc(hidden)]` `test_*` accessors give access to its
// resources, its expiry timer and its idle time, and `test_make_timer_overdue`
// makes the timer overdue (timeouts are unsigned). Missing image descriptions are
// null `PImageDescription`s; the cache is an `Option` so that `cache.reset()`
// drops it.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_compositor::helpers::cm::color_management::{
    PImageDescription, default_hdr_image_description, default_srgb_image_description,
};
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::event_loop::event_loop_timer::EventLoopTimer;
use hyperwm_compositor::output::work_buffer_pool::{WorkBufferPool, test_make_timer_overdue};
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::texture::{ITexture, TextureBase};
use hyperwm_drm::{
    DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_XRGB2101010,
};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Display, EventLoop};

/// Counters of the work buffers' allocations.
#[derive(Default)]
struct WorkBufferStats {
    created: Cell<i32>,
    allocated: Cell<i32>,
    destroyed: Cell<i32>,
    prepared: Cell<i32>,
    fail_allocation: Cell<bool>,
    fail_creation: Cell<bool>,
}

fn bump(c: &Cell<i32>) {
    c.set(c.get() + 1);
}

/// A work buffer texture that counts its allocations.
struct WorkBufferTexture {
    base: TextureBase,
    allocations: Cell<i32>,
}

impl Object for WorkBufferTexture {}
hyperwm_utils::impl_castable!(WorkBufferTexture: dyn ITexture);

impl ITexture for WorkBufferTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn allocate(&self, size: &Vector2D, format: u32) {
        bump(&self.allocations);
        self.base.size.set(*size);
        self.base.drm_format.set(format);
    }

    fn update(&self, _: u32, _: *mut u8, _: u32, _: &Region) {}
}

fn texture() -> Sp<WorkBufferTexture> {
    make_shared(WorkBufferTexture {
        base: TextureBase::default(),
        allocations: Cell::new(0),
    })
}

/// A work buffer framebuffer that counts its allocations.
struct WorkBufferFramebuffer {
    base: FramebufferBase,
    stats: Rc<WorkBufferStats>,
}

impl WorkBufferFramebuffer {
    fn new(stats: Rc<WorkBufferStats>) -> WorkBufferFramebuffer {
        bump(&stats.created);
        WorkBufferFramebuffer {
            base: FramebufferBase::default(),
            stats,
        }
    }
}

impl Object for WorkBufferFramebuffer {
    fn destructor(&self) {
        bump(&self.stats.destroyed);
    }
}
hyperwm_utils::impl_castable!(WorkBufferFramebuffer: dyn IFramebuffer);

impl IFramebuffer for WorkBufferFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }

    fn release(&self) {
        self.base.fb_allocated.set(false);
        self.base.tex.reset();
        self.base.size.set(Vector2D::default());
    }

    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        false
    }

    fn bind(&self) {}

    fn add_stencil(&self, texture: Sp<dyn ITexture>) {
        self.base.stencil_tex.set(texture);
    }

    fn internal_alloc(&self, w: i32, h: i32, _: DrmFormatCode) -> bool {
        bump(&self.stats.allocated);
        // Match GL's attachment reallocation so detaching after alloc fails
        // these tests even if the returned framebuffer has no mirror.
        let mirror = self.base.mirror_tex.get();
        if mirror.valid() {
            mirror.allocate(
                &Vector2D::new(w as f64, h as f64),
                mirror.texture_base().drm_format.get(),
            );
        }
        if self.stats.fail_allocation.get() {
            return false;
        }
        self.base.tex.set(upcast!(texture(), dyn ITexture));
        true
    }
}

/// The fixture of the work buffer pool tests.
struct Fixture {
    stats: Rc<WorkBufferStats>,
    _display: Display,
    _event_loop: EventLoop,
}

impl Fixture {
    fn new() -> Fixture {
        let display = Display::create().expect("wl_display_create");
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(&display, &event_loop));
        Fixture {
            stats: Rc::new(WorkBufferStats::default()),
            _display: display,
            _event_loop: event_loop,
        }
    }

    fn pool(&self, limit: u64) -> Option<WorkBufferPool> {
        let create_stats = self.stats.clone();
        let prepare_stats = self.stats.clone();
        Some(WorkBufferPool::new(
            Rc::new(move || -> Sp<dyn IFramebuffer> {
                if create_stats.fail_creation.get() {
                    return Sp::null();
                }
                upcast!(
                    make_shared(WorkBufferFramebuffer::new(create_stats.clone())),
                    dyn IFramebuffer
                )
            }),
            Rc::new(move || bump(&prepare_stats.prepared)),
            limit,
        ))
    }

    fn default_pool(&self) -> Option<WorkBufferPool> {
        self.pool(WorkBufferPool::BYTE_LIMIT)
    }

    fn age(&self, pool: &WorkBufferPool) {
        pool.test_age(Duration::from_secs(6));
    }

    fn tick(&self, pool: &WorkBufferPool) {
        let timer = pool.test_expiry_timer();
        assert!(timer.valid());
        test_make_timer_overdue(&timer);
        G_EVENT_LOOP_MANAGER.pin().on_timer_fire();
    }

    fn timer(&self, pool: &WorkBufferPool) -> Sp<EventLoopTimer> {
        pool.test_expiry_timer()
    }

    fn count(&self, pool: &WorkBufferPool) -> usize {
        pool.test_resource_count()
    }

    fn idle_observed(&self, pool: &WorkBufferPool) -> bool {
        pool.test_idle_observed()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        G_EVENT_LOOP_MANAGER.reset();
    }
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn none() -> PImageDescription {
    PImageDescription::default()
}

#[test]
fn work_buffer_pool_test_reuses_exact_size_without_allocation() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let buffer = cache.acquire(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(buffer.valid());
    let original: Wp<dyn IFramebuffer> = buffer.downgrade();
    drop(buffer);

    let reused = cache.acquire(&v(100.0, 200.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(reused == original.lock());
    assert_eq!(f.stats.created.get(), 1);
    assert_eq!(f.stats.allocated.get(), 1);
}

#[test]
fn work_buffer_pool_test_serial_sizes_keep_bounded_warm_cache() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    for size in 100..120 {
        let buffer = cache.acquire(
            &v(size as f64, size as f64),
            DRM_FORMAT_ARGB8888,
            none(),
            false,
        );
        assert!(buffer.valid());
        assert_eq!(
            buffer.framebuffer_base().size.get(),
            v(size as f64, size as f64)
        );
    }
    assert_eq!(f.stats.created.get(), 8);
    assert_eq!(f.count(&cache), 8);
}

#[test]
fn work_buffer_pool_test_exact_isolated_acquisition_detaches_mirror_and_keeps_stencil() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let mut buffer = cache.acquire(
        &v(100.0, 100.0),
        DRM_FORMAT_ARGB8888,
        default_hdr_image_description(),
        false,
    );
    let mirror = texture();
    let stencil = texture();
    assert!(buffer.valid());
    mirror
        .base
        .image_description
        .set(default_hdr_image_description());
    buffer.add_stencil(upcast!(stencil.clone(), dyn ITexture));
    buffer.enable_mirror(upcast!(mirror.clone(), dyn ITexture));
    let mirror_allocations = mirror.allocations.get();
    let original: Wp<dyn IFramebuffer> = buffer.downgrade();
    drop(std::mem::replace(&mut buffer, Sp::null()));

    // Default monitor acquisitions must keep the attachment.
    buffer = cache.acquire(
        &v(100.0, 100.0),
        DRM_FORMAT_ARGB8888,
        default_hdr_image_description(),
        false,
    );
    assert!(buffer.valid());
    assert!(buffer == original.lock());
    assert!(buffer.get_mirror_texture() == mirror);
    drop(std::mem::replace(&mut buffer, Sp::null()));

    buffer = cache.acquire(
        &v(100.0, 100.0),
        DRM_FORMAT_ARGB8888,
        default_srgb_image_description(),
        true,
    );
    assert!(buffer.valid());
    assert!(buffer == original.lock());
    assert!(!buffer.get_mirror_texture().valid());
    assert!(buffer.get_stencil_tex() == stencil);
    assert!(buffer.image_description() == default_srgb_image_description());
    assert!(mirror.base.image_description.get() == default_hdr_image_description());
    assert_eq!(mirror.allocations.get(), mirror_allocations);
}

#[test]
fn work_buffer_pool_test_isolated_format_and_size_changes_detach_before_reallocating() {
    let f = Fixture::new();
    for size in [v(100.0, 100.0), v(50.0, 100.0)] {
        let cache = f.pool(100 * 100 * 8).unwrap();
        let mut buffer = cache.acquire(
            &v(100.0, 100.0),
            DRM_FORMAT_ABGR16161616F,
            default_hdr_image_description(),
            false,
        );
        let mirror = texture();
        let stencil = texture();
        assert!(buffer.valid());
        mirror.base.drm_format.set(DRM_FORMAT_XRGB2101010);
        buffer.add_stencil(upcast!(stencil.clone(), dyn ITexture));
        buffer.enable_mirror(upcast!(mirror.clone(), dyn ITexture));
        let mirror_allocations = mirror.allocations.get();
        let original: Wp<dyn IFramebuffer> = buffer.downgrade();
        drop(std::mem::replace(&mut buffer, Sp::null()));

        // The old allocation fills the budget, forcing reuse rather than a
        // new framebuffer that would hide an attached-mirror regression.
        buffer = cache.acquire(
            &size,
            DRM_FORMAT_ARGB8888,
            default_srgb_image_description(),
            true,
        );
        assert!(buffer.valid());
        assert!(buffer == original.lock());
        assert_eq!(buffer.framebuffer_base().size.get(), size);
        assert_eq!(
            buffer.framebuffer_base().drm_format.get(),
            DRM_FORMAT_ARGB8888
        );
        assert!(buffer.image_description() == default_srgb_image_description());
        assert!(!buffer.get_mirror_texture().valid());
        assert!(buffer.get_stencil_tex() == stencil);
        assert_eq!(mirror.allocations.get(), mirror_allocations);
        assert_eq!(mirror.base.size.get(), v(100.0, 100.0));
        assert_eq!(mirror.base.drm_format.get(), DRM_FORMAT_XRGB2101010);
        assert_eq!(f.count(&cache), 1);
    }
}

#[test]
fn work_buffer_pool_test_failed_isolated_detachment_or_resize_drops_entry_without_touching_mirror()
{
    let f = Fixture::new();
    for format in [DRM_FORMAT_ARGB8888, DRM_FORMAT_XRGB2101010] {
        let cache = f.pool(100 * 100 * 4).unwrap();
        let buffer = cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false);
        let mirror = texture();
        assert!(buffer.valid());
        buffer.enable_mirror(upcast!(mirror.clone(), dyn ITexture));
        let mirror_allocations = mirror.allocations.get();
        drop(buffer);

        f.stats.fail_allocation.set(true);
        assert!(
            !cache
                .acquire(
                    &v(100.0, 100.0),
                    format,
                    default_srgb_image_description(),
                    true
                )
                .valid()
        );
        assert_eq!(f.count(&cache), 0);
        assert_eq!(mirror.allocations.get(), mirror_allocations);

        f.stats.fail_allocation.set(false);
        assert!(
            cache
                .acquire(
                    &v(100.0, 100.0),
                    format,
                    default_srgb_image_description(),
                    true
                )
                .valid()
        );
        assert_eq!(f.count(&cache), 1);
    }
}

#[test]
fn work_buffer_pool_test_invalid_isolated_requests_leave_cached_mirror_attached() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let buffer = cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false);
    let mirror = texture();
    assert!(buffer.valid());
    buffer.enable_mirror(upcast!(mirror.clone(), dyn ITexture));
    let allocations = f.stats.allocated.get();
    let original: Wp<dyn IFramebuffer> = buffer.downgrade();
    drop(buffer);

    assert!(
        !cache
            .acquire(
                &v(0.0, 100.0),
                DRM_FORMAT_ARGB8888,
                default_srgb_image_description(),
                true
            )
            .valid()
    );
    assert!(
        !cache
            .acquire(
                &v(100.0, 100.0),
                DRM_FORMAT_INVALID,
                default_srgb_image_description(),
                true
            )
            .valid()
    );
    assert_eq!(f.count(&cache), 1);
    assert_eq!(f.stats.allocated.get(), allocations);
    assert!(!original.expired());
    assert!(original.lock().get_mirror_texture() == mirror);
}

#[test]
fn work_buffer_pool_test_alternating_sizes_allocate_only_during_warmup() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    assert!(
        cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert!(
        cache
            .acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert_eq!(f.stats.allocated.get(), 2);

    for _ in 0..20 {
        assert!(
            cache
                .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
                .valid()
        );
        assert!(
            cache
                .acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false)
                .valid()
        );
    }
    assert_eq!(f.stats.allocated.get(), 2);
    assert_eq!(f.stats.created.get(), 2);
    assert_eq!(f.count(&cache), 2);
}

#[test]
fn work_buffer_pool_test_prefers_exact_match_to_resizing_other_idle_buffer() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let first = cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false);
    let second = cache.acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false);
    let exact: Wp<dyn IFramebuffer> = second.downgrade();
    drop(first);
    drop(second);

    let reused = cache.acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(reused == exact.lock());
    assert_eq!(f.stats.allocated.get(), 2);
}

#[test]
fn work_buffer_pool_test_concurrent_use_honors_entry_limit_and_resizes_only_idle_entry() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let mut held: Vec<Sp<dyn IFramebuffer>> = Vec::new();
    for _ in 0..8 {
        held.push(cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false));
        assert!(held.last().unwrap().valid());
    }
    assert!(
        !cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    let released: Wp<dyn IFramebuffer> = held.last().unwrap().downgrade();
    held.pop();
    let reused = cache.acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(reused == released.lock());
    assert_eq!(f.stats.created.get(), 8);
}

#[test]
fn work_buffer_pool_test_budget_preserves_four_byte_baseline_and_counts_fp16_as_eight_bytes() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    assert!(
        cache
            .acquire(&v(8192.0, 8192.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert!(
        cache
            .acquire(&v(8192.0, 8192.0), DRM_FORMAT_XRGB2101010, none(), false)
            .valid()
    );
    assert!(
        !cache
            .acquire(&v(8192.0, 8192.0), DRM_FORMAT_ABGR16161616F, none(), false)
            .valid()
    );
    assert!(
        !cache
            .acquire(&v(8192.0, 4097.0), DRM_FORMAT_ABGR16161616F, none(), false)
            .valid()
    );
    assert!(
        cache
            .acquire(&v(8192.0, 4096.0), DRM_FORMAT_ABGR16161616F, none(), false)
            .valid()
    );
    assert_eq!(f.stats.created.get(), 1);
}

#[test]
fn work_buffer_pool_test_busy_allocations_stay_accounted_and_cannot_be_evicted() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let first = cache.acquire(&v(8192.0, 4096.0), DRM_FORMAT_ARGB8888, none(), false);
    let second = cache.acquire(&v(8192.0, 4096.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(first.valid());
    assert!(second.valid());
    f.age(&cache);
    f.tick(&cache);
    assert!(
        !cache
            .acquire(&v(1.0, 1.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert_eq!(f.count(&cache), 2);
    assert_eq!(f.stats.destroyed.get(), 0);

    drop(second);
    let replacement = cache.acquire(&v(4096.0, 4096.0), DRM_FORMAT_ABGR16161616F, none(), false);
    assert!(replacement.valid());
    assert_eq!(first.framebuffer_base().size.get(), v(8192.0, 4096.0));
    assert_eq!(f.stats.created.get(), 2);
}

#[test]
fn work_buffer_pool_test_evicts_only_idle_entries_to_fit_byte_budget() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let held = cache.acquire(&v(4096.0, 4096.0), DRM_FORMAT_ARGB8888, none(), false);
    let mut idle: Vec<Sp<dyn IFramebuffer>> = Vec::new();
    for _ in 0..3 {
        idle.push(cache.acquire(&v(4096.0, 4096.0), DRM_FORMAT_ARGB8888, none(), false));
    }
    idle.clear();

    assert!(
        cache
            .acquire(&v(12288.0, 4096.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert_eq!(f.count(&cache), 2);
    assert_eq!(f.stats.created.get(), 4);
    assert_eq!(f.stats.destroyed.get(), 2);
    assert_eq!(held.framebuffer_base().size.get(), v(4096.0, 4096.0));
}

#[test]
fn work_buffer_pool_test_impossible_request_does_not_evict_idle_entries() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let _held = cache.acquire(&v(8192.0, 4096.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(
        cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert!(
        !cache
            .acquire(&v(8192.0, 8192.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert_eq!(f.count(&cache), 2);
    assert_eq!(f.stats.destroyed.get(), 0);
}

#[test]
fn work_buffer_pool_test_allocation_failures_do_not_poison_cache_or_accounting() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    f.stats.fail_creation.set(true);
    assert!(
        !cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    f.stats.fail_creation.set(false);
    f.stats.fail_allocation.set(true);
    assert!(
        !cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert_eq!(f.count(&cache), 0);

    f.stats.fail_allocation.set(false);
    // Fill the byte budget so the next miss must resize this idle allocation.
    assert!(
        cache
            .acquire(&v(8192.0, 8192.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    f.stats.fail_allocation.set(true);
    assert!(
        !cache
            .acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert_eq!(f.count(&cache), 0);
    assert_eq!(f.stats.destroyed.get(), 2);

    f.stats.fail_allocation.set(false);
    assert!(
        cache
            .acquire(&v(8192.0, 8192.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
}

#[test]
fn work_buffer_pool_test_rejects_invalid_dimensions_and_formats_before_allocation() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    for size in [
        v(0.0, 100.0),
        v(-1.0, 100.0),
        v(100.0, 0.0),
        v(100.0, -1.0),
        v(0.5, 100.0),
        v(100.0, 1.5),
        v(f64::NAN, 100.0),
        v(100.0, f64::INFINITY),
        v(i32::MAX as f64 + 1.0, 100.0),
        v(100.0, i32::MAX as f64 + 1.0),
        v(f64::MAX, f64::MAX),
        v(i32::MAX as f64, i32::MAX as f64),
    ] {
        assert!(
            !cache
                .acquire(&size, DRM_FORMAT_ABGR16161616F, none(), false)
                .valid()
        );
    }
    assert!(
        !cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_INVALID, none(), false)
            .valid()
    );
    let unbounded = f.pool(u64::MAX).unwrap();
    assert!(
        !unbounded
            .acquire(
                &v(i32::MAX as f64, i32::MAX as f64),
                DRM_FORMAT_ABGR16161616F,
                none(),
                false
            )
            .valid()
    );
    assert_eq!(f.stats.created.get(), 0);
}

#[test]
fn work_buffer_pool_test_timer_expires_idle_buffers_without_further_requests_and_rearms_after_reuse()
 {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let buffer = cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false);
    let original: Wp<dyn IFramebuffer> = buffer.downgrade();
    drop(buffer);
    f.tick(&cache);
    assert!(f.idle_observed(&cache));
    f.age(&cache);
    f.tick(&cache);

    assert!(original.expired());
    assert_eq!(f.stats.prepared.get(), 1);
    assert_eq!(f.count(&cache), 0);
    assert!(!f.timer(&cache).armed());

    assert!(
        cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    assert!(f.timer(&cache).armed());
}

#[test]
fn work_buffer_pool_test_held_buffer_gets_full_idle_grace_period_after_release() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let held = cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false);
    f.age(&cache);
    f.tick(&cache);
    assert_eq!(f.count(&cache), 1);
    assert!(!f.idle_observed(&cache));
    assert_eq!(f.stats.prepared.get(), 0);

    drop(held);
    f.tick(&cache);
    assert!(f.idle_observed(&cache));
    assert_eq!(f.count(&cache), 1);
    f.age(&cache);
    f.tick(&cache);
    assert_eq!(f.count(&cache), 0);
}

#[test]
fn work_buffer_pool_test_reacquisition_resets_idle_age() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    assert!(
        cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    f.age(&cache);
    assert!(
        cache
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    f.tick(&cache);
    assert_eq!(f.count(&cache), 1);
    assert_eq!(f.stats.destroyed.get(), 0);
}

#[test]
fn work_buffer_pool_test_destruction_cancels_timer_even_with_other_timer_references() {
    let f = Fixture::new();
    let mut cache = f.default_pool();
    assert!(
        cache
            .as_ref()
            .unwrap()
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    let expiry = f.timer(cache.as_ref().unwrap());
    test_make_timer_overdue(&expiry);
    cache.take();
    assert!(expiry.cancelled());
    assert!(!expiry.armed());
    assert_eq!(f.stats.destroyed.get(), 1);
    G_EVENT_LOOP_MANAGER.pin().on_timer_fire();
    assert_eq!(f.stats.prepared.get(), 1);
}

#[test]
fn work_buffer_pool_test_destruction_after_event_loop_teardown_is_safe() {
    let f = Fixture::new();
    let mut cache = f.default_pool();
    assert!(
        cache
            .as_ref()
            .unwrap()
            .acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    let expiry = f.timer(cache.as_ref().unwrap());
    G_EVENT_LOOP_MANAGER.reset();
    cache.take();
    assert!(expiry.cancelled());
    assert_eq!(f.stats.destroyed.get(), 1);
}

#[test]
fn work_buffer_pool_test_image_description_changes_propagate_to_held_and_idle_buffers() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let held = cache.acquire(
        &v(100.0, 100.0),
        DRM_FORMAT_ARGB8888,
        default_srgb_image_description(),
        false,
    );
    let idle = cache.acquire(
        &v(200.0, 200.0),
        DRM_FORMAT_ARGB8888,
        default_srgb_image_description(),
        false,
    );
    assert!(held.valid());
    assert!(idle.valid());
    let cached: Wp<dyn IFramebuffer> = idle.downgrade();
    drop(idle);

    cache.set_image_description(default_hdr_image_description());
    assert!(held.image_description() == default_hdr_image_description());
    assert!(!cached.expired());
    assert!(cached.lock().image_description() == default_hdr_image_description());

    let reused = cache.acquire(
        &v(200.0, 200.0),
        DRM_FORMAT_ARGB8888,
        default_hdr_image_description(),
        false,
    );
    assert!(reused == cached.lock());
    assert_eq!(f.stats.allocated.get(), 2);
}

#[test]
fn work_buffer_pool_test_unused_iteration_skips_held_buffers() {
    let f = Fixture::new();
    let cache = f.default_pool().unwrap();
    let _held = cache.acquire(&v(100.0, 100.0), DRM_FORMAT_ARGB8888, none(), false);
    assert!(
        cache
            .acquire(&v(200.0, 200.0), DRM_FORMAT_ARGB8888, none(), false)
            .valid()
    );
    let visited = Rc::new(RefCell::new(0));
    let counter = visited.clone();
    cache.for_each_unused(&move |buffer: Sp<dyn IFramebuffer>| {
        assert_eq!(buffer.framebuffer_base().size.get(), v(200.0, 200.0));
        *counter.borrow_mut() += 1;
    });
    assert_eq!(*visited.borrow(), 1);
}
