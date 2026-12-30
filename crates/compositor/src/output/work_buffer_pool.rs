// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// The pool's members live in a shared inner object (`Rc<PoolInner>`): the expiry timer's callback holds it weakly, so the pool itself stays a plain member of `MonitorResources`, and its destructor (cancel the timer, prepare the release) is `Drop`.
// The callbacks are `Rc<dyn Fn>` (docs/CONVENTIONS.md, section 4); a resource's `idle_since` is a `Cell` so the expiry pass can update it while it scans the resources.
// The expiry pass removes entries with an index loop that calls the release callback outside the resources' borrow (docs/CONVENTIONS.md, section 2), still before the first expired entry is erased.
// Unsigned budget arithmetic (the byte limit minus the busy bytes) wraps.
// The `#[doc(hidden)]` `test_*` accessors at the end of the file expose private members to integration tests.

use std::cell::Cell;
use std::rc::{Rc, Weak};
use std::time::Duration;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Sp, make_shared};

use crate::helpers::cm::color_management::PImageDescription;
use crate::helpers::format::{DrmFormatCode, get_pixel_format_from_drm, pixels_per_block};
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::render::framebuffer::IFramebuffer;

const MAX_WORK_BUFFERS: usize = 8;
const IDLE_TIMEOUT: Duration = Duration::from_secs(5);
const POLL_INTERVAL: Duration = Duration::from_secs(1);

fn buffer_bytes(size: &Vector2D, format: DrmFormatCode, limit: u64) -> Option<u64> {
    // Validate before converting the floating-point dimensions to alloc()'s ints.
    if !size.x.is_finite()
        || !size.y.is_finite()
        || size.x <= 0.0
        || size.y <= 0.0
        || size.x > i32::MAX as f64
        || size.y > i32::MAX as f64
        || size.x.floor() != size.x
        || size.y.floor() != size.y
    {
        return None;
    }

    let format = get_pixel_format_from_drm(format)?;
    if format.bytes_per_block == 0 || pixels_per_block(format) != 1 {
        return None;
    }

    let pixels = size.x as u64 * size.y as u64;
    if pixels > limit / format.bytes_per_block as u64 {
        return None;
    }

    Some(pixels * format.bytes_per_block as u64)
}

/// One pooled work buffer and when it became idle.
struct Resource {
    buffer: Sp<dyn IFramebuffer>,
    bytes: u64,
    idle_since: Cell<Option<SteadyTp>>,
}

/// The shared state of the work buffer pool.
struct PoolInner {
    create_buffer: Rc<dyn Fn() -> Sp<dyn IFramebuffer>>,
    prepare_release: Rc<dyn Fn()>,
    byte_limit: u64,
    resources: Mut<Vec<Resource>>,
    expiry_timer: Mut<Sp<EventLoopTimer>>,
    /// The inner object itself, for the timer's callback.
    self_: Weak<PoolInner>,
}

/// A pool of work buffers that expire after being idle.
pub struct WorkBufferPool {
    inner: Rc<PoolInner>,
}

impl WorkBufferPool {
    pub const BYTE_LIMIT: u64 = 256 * 1024 * 1024;

    /// Creates a new instance.
    pub fn new(
        create_buffer: Rc<dyn Fn() -> Sp<dyn IFramebuffer>>,
        prepare_release: Rc<dyn Fn()>,
        byte_limit: u64,
    ) -> WorkBufferPool {
        WorkBufferPool {
            inner: Rc::new_cyclic(|this| PoolInner {
                create_buffer,
                prepare_release,
                byte_limit,
                resources: Mut::new(Vec::new()),
                expiry_timer: Mut::new(Sp::null()),
                self_: this.clone(),
            }),
        }
    }

    /// Acquires.
    pub fn acquire(
        &self,
        size: &Vector2D,
        format: DrmFormatCode,
        image_description: PImageDescription,
        detach_mirror: bool,
    ) -> Sp<dyn IFramebuffer> {
        self.inner
            .acquire(size, format, image_description, detach_mirror)
    }

    /// Sets the image description.
    pub fn set_image_description(&self, image_description: PImageDescription) {
        let buffers: Vec<Sp<dyn IFramebuffer>> = self
            .inner
            .resources
            .with(|r| r.iter().map(|res| res.buffer.clone()).collect());
        for buffer in buffers {
            buffer.set_image_description(image_description.clone());
        }
    }

    /// Calls the callback for each unused.
    pub fn for_each_unused(&self, callback: &dyn Fn(Sp<dyn IFramebuffer>)) {
        let mut i = 0;
        loop {
            // one buffer at a time, outside the resources' borrow, so the
            // callback may call back into the pool
            let entry = self.inner.resources.with(|r| {
                r.get(i).map(|resource| {
                    if resource.buffer.strong_ref() > 1 {
                        Sp::null()
                    } else {
                        resource.buffer.clone()
                    }
                })
            });
            let Some(buffer) = entry else {
                break;
            };
            i += 1;
            if !buffer.valid() {
                continue;
            }
            callback(buffer);
        }
    }
}

impl Drop for WorkBufferPool {
    /// Releases the resources of the value.
    fn drop(&mut self) {
        let timer = self.inner.expiry_timer.get();
        if timer.valid() {
            timer.cancel();
            if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
                event_loop.remove_timer(timer);
            }
        }

        if !self.inner.resources.is_empty() {
            (self.inner.prepare_release)();
        }
    }
}

impl PoolInner {
    fn arm_timer(&self) {
        let timer = self.expiry_timer.get();
        if !timer.valid() {
            let weak = self.self_.clone();
            let timer = make_shared(EventLoopTimer::new(
                Some(POLL_INTERVAL),
                Rc::new(move |_| {
                    if let Some(this) = weak.upgrade() {
                        this.expire();
                    }
                }),
            ));
            self.expiry_timer.set(timer.clone());
            G_EVENT_LOOP_MANAGER.pin().add_timer(timer);
        } else if !timer.armed() {
            timer.update_timeout(Some(POLL_INTERVAL));
        }
    }

    /// `expire()`.
    fn expire(&self) {
        let now = steady_now();
        let mut prepared = false;
        let mut i = 0;
        loop {
            let expired = self.resources.with(|r| {
                let resource = r.get(i)?;
                if resource.buffer.strong_ref() > 1 {
                    resource.idle_since.set(None);
                    return Some(false);
                }

                // References can be held across timer ticks. Start the idle grace period
                // when we observe their release, rather than aging an in-use allocation.
                if resource.idle_since.get().is_none() {
                    resource.idle_since.set(Some(now));
                }
                let idle_since = resource.idle_since.get().unwrap_or(now);
                Some(now.saturating_sub(idle_since) >= IDLE_TIMEOUT)
            });

            match expired {
                None => break,
                Some(false) => i += 1,
                Some(true) => {
                    if !prepared {
                        (self.prepare_release)();
                        prepared = true;
                    }
                    let removed = self.resources.remove(i);
                    drop(removed);
                }
            }
        }

        // No periodic wakeups once the pool is empty. acquire() rearms it.
        if !self.resources.is_empty() {
            self.arm_timer();
        }
    }

    /// Acquires.
    fn acquire(
        &self,
        size: &Vector2D,
        format: DrmFormatCode,
        image_description: PImageDescription,
        detach_mirror: bool,
    ) -> Sp<dyn IFramebuffer> {
        let Some(bytes) = buffer_bytes(size, format, self.byte_limit) else {
            return Sp::null();
        };

        let exact = self.resources.with(|r| {
            r.iter().position(|resource| {
                resource.buffer.strong_ref() == 1
                    && resource.buffer.is_allocated()
                    && resource.buffer.framebuffer_base().size.get() == *size
                    && resource.buffer.framebuffer_base().drm_format.get() == format
            })
        });
        if let Some(exact) = exact {
            let buffer = self.resources.with(|r| r[exact].buffer.clone());
            if detach_mirror {
                buffer.disable_mirror();
            }
            if !buffer.is_allocated() {
                let removed = self.resources.remove(exact);
                drop(removed);
                return Sp::null();
            }
            self.resources.with(|r| r[exact].idle_since.set(None));
            buffer.set_image_description(image_description);
            return buffer;
        }

        let mut allocated_bytes: u64 = 0;
        let mut busy_bytes: u64 = 0;
        self.resources.with(|r| {
            for resource in r {
                allocated_bytes = allocated_bytes.wrapping_add(resource.bytes);
                if resource.buffer.strong_ref() > 1 {
                    busy_bytes = busy_bytes.wrapping_add(resource.bytes);
                }
            }
        });
        if bytes > self.byte_limit.wrapping_sub(busy_bytes) {
            return Sp::null();
        }

        // Keep a bounded warm cache of recurring sizes. Resize an idle entry only
        // when retaining it alongside the new allocation would exceed either limit.
        let mut buffer: Sp<dyn IFramebuffer> = Sp::null();
        if self.resources.len() >= MAX_WORK_BUFFERS
            || bytes > self.byte_limit.wrapping_sub(allocated_bytes)
        {
            let idle = self.resources.with(|r| {
                r.iter()
                    .position(|resource| resource.buffer.strong_ref() == 1)
            });
            let Some(idle) = idle else {
                return Sp::null();
            };

            let removed = self.resources.remove(idle);
            allocated_bytes = allocated_bytes.wrapping_sub(removed.bytes);
            buffer = removed.buffer;
        }

        let mut i = 0;
        while bytes > self.byte_limit.wrapping_sub(allocated_bytes) {
            let entry = self.resources.with(|r| {
                r.get(i)
                    .map(|resource| (resource.buffer.strong_ref() > 1, resource.bytes))
            });
            let Some((busy, entry_bytes)) = entry else {
                break;
            };
            if busy {
                i += 1;
                continue;
            }
            allocated_bytes = allocated_bytes.wrapping_sub(entry_bytes);
            let removed = self.resources.remove(i);
            drop(removed);
        }

        if !buffer.valid() {
            buffer = (self.create_buffer)();
        }
        // Allocating can reallocate an attached output mirror texture. Detach
        // it before changing either the dimensions or format for an isolated scene.
        if buffer.valid() && detach_mirror {
            buffer.disable_mirror();
        }
        // A failed resize may have already destroyed the old allocation. Drop it
        // instead of retaining stale size/accounting or returning an invalid FB.
        if !buffer.valid() || !buffer.alloc(size.x as i32, size.y as i32, format) {
            return Sp::null();
        }

        buffer.set_image_description(image_description);
        self.resources.push(Resource {
            buffer: buffer.clone(),
            bytes,
            idle_since: Cell::new(None),
        });
        self.arm_timer();
        buffer
    }
}

// What the pool's test program reads and changes.
impl WorkBufferPool {
    /// Tests the resource count.
    #[doc(hidden)]
    pub fn test_resource_count(&self) -> usize {
        self.inner.resources.len()
    }

    /// Tests the idle observed.
    #[doc(hidden)]
    pub fn test_idle_observed(&self) -> bool {
        self.inner
            .resources
            .with(|r| r[0].idle_since.get().is_some())
    }

    /// Makes every resource idle since `age` ago.
    #[doc(hidden)]
    pub fn test_age(&self, age: Duration) {
        let since = steady_now().saturating_sub(age);
        self.inner.resources.with(|r| {
            r.iter()
                .for_each(|resource| resource.idle_since.set(Some(since)))
        });
    }

    /// Tests the expiry timer.
    #[doc(hidden)]
    pub fn test_expiry_timer(&self) -> Sp<EventLoopTimer> {
        self.inner.expiry_timer.get()
    }
}

/// Makes the timer overdue: it expired a second ago (the timeouts are
/// unsigned).
#[doc(hidden)]
pub fn test_make_timer_overdue(timer: &EventLoopTimer) {
    timer
        .expires
        .set(Some(steady_now().saturating_sub(Duration::from_secs(1))));
}
