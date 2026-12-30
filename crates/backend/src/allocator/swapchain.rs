// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `next` takes `Option<&mut i32>` for the age; `current_options()` returns a
// clone.
// A buffer handed out for the first time since it was allocated reports age 0,
// so that the renderer repaints all of it; reporting the swapchain length would
// leave a buffer whose first frames never reached the screen (commits refused
// while the first modesets run) with uninitialised memory outside the damage,
// which shows stale memory of other programs on screen. Only a caller that asks
// for the age (the renderer, which then draws into the buffer) uses up the
// buffer's first time: one taken without it, such as the buffer
// `ensure_buffer_present` attaches for a modeset before it rolls the swapchain
// back, still reports age 0 to the renderer.

//! Swapchains: a ring of buffers from one allocator.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::allocator::allocator::{AllocatorBufferParams, IAllocator};
use crate::backend::backend::{BackendLogLevel, IBackendImplementation};
use crate::buffer::buffer::IBuffer;
use crate::output::output::IOutput;
use crate::utils::format_utils::{drm_modifier_to_name, fourcc_to_name};

/// The swapchain options.
#[derive(Clone, Default)]
pub struct SwapchainOptions {
    pub length: usize,
    pub size: Vector2D,
    /// `DRM_FORMAT_INVALID` lets the swapchain choose a format (and modifier).
    pub format: u32,
    pub scanout: bool,
    /// requires scanout = true
    pub cursor: bool,
    /// if true, will force linear
    pub multigpu: bool,
    pub scanout_output: Wp<dyn IOutput>,
}

/// A swapchain of buffers.
// member destruction order. The buffers must die while the allocator is
// still alive; Rust drops fields in declaration order, so `buffers` is declared before `allocator`. A buffer's destructor
// (e.g. `DrmDumbBuffer::destructor`) pins its allocator, which must not have expired
// when the swapchain held the last strong reference to it.
pub struct Swapchain {
    pub(crate) self_: Mut<Wp<Swapchain>>,
    pub(crate) options: Mut<SwapchainOptions>,
    pub(crate) buffers: Mut<Vec<Sp<dyn IBuffer>>>,
    pub(crate) allocator: Mut<Sp<dyn IAllocator>>,
    pub(crate) backend_impl: Mut<Wp<dyn IBackendImplementation>>,
    pub(crate) last_acquired: Mut<i32>,
    /// HyperWM: per buffer, whether it has not been handed out to a caller asking for its age
    /// since it was allocated.
    pub(crate) fresh: Mut<Vec<bool>>,
}

impl Object for Swapchain {}
hyperwm_utils::impl_castable!(Swapchain);

impl Swapchain {
    pub fn create(
        allocator: Sp<dyn IAllocator>,
        backend_impl: Sp<dyn IBackendImplementation>,
    ) -> Sp<Swapchain> {
        let p = make_shared(Swapchain::new(allocator, backend_impl));
        p.self_.set(p.downgrade());
        p
    }

    /// Creates the swapchain.
    fn new(
        allocator: Sp<dyn IAllocator>,
        backend_impl: Sp<dyn IBackendImplementation>,
    ) -> Swapchain {
        let s = Swapchain {
            self_: Mut::new(Wp::default()),
            options: Mut::new(SwapchainOptions::default()),
            buffers: Mut::new(Vec::new()),
            allocator: Mut::new(allocator.clone()),
            backend_impl: Mut::new(backend_impl.downgrade()),
            last_acquired: Mut::new(0),
            fresh: Mut::new(Vec::new()),
        };

        if !allocator.valid() || !backend_impl.valid() {
            return s;
        }

        s
    }

    pub fn reconfigure(&self, options: &SwapchainOptions) -> bool {
        let allocator = self.allocator.get();
        if !allocator.valid() {
            return false;
        }

        if options.size == Vector2D::default() || options.length == 0 {
            // clear the swapchain
            allocator
                .get_backend()
                .log(BackendLogLevel::Debug, "Swapchain: Clearing");
            self.buffers.clear();
            self.fresh.set(Vec::new());
            self.options.set(options.clone());
            return true;
        }

        let current = self.options.get();
        if (options.format == current.format || options.format == hyperwm_drm::DRM_FORMAT_INVALID)
            && options.size == current.size
            && options.length == current.length
            && self.buffers.len() == current.length
        {
            return true; // no need to reconfigure
        }

        if (options.format == current.format || options.format == hyperwm_drm::DRM_FORMAT_INVALID)
            && options.size == current.size
        {
            let ok = self.resize(options.length);
            if !ok {
                return false;
            }

            self.options.set(options.clone());

            let current = self.options.get();
            allocator.get_backend().log(
                BackendLogLevel::Debug,
                &format!(
                    "Swapchain: Resized a {} {} swapchain to length {}",
                    current.size,
                    fourcc_to_name(current.format),
                    current.length
                ),
            );
            return true;
        }

        let ok = self.full_reconfigure(options);
        if !ok {
            return false;
        }

        self.options.set(options.clone());
        if self.options.borrow().format == hyperwm_drm::DRM_FORMAT_INVALID {
            let format = self.buffers.at(0).dmabuf().format;
            self.options.borrow_mut().format = format;
        }

        let current = self.options.get();
        allocator.get_backend().log(
            BackendLogLevel::Debug,
            &format!(
                "Swapchain: Reconfigured a swapchain to {} {} of length {}",
                current.size,
                fourcc_to_name(current.format),
                current.length
            ),
        );
        true
    }

    pub fn contains(&self, buffer: Sp<dyn IBuffer>) -> bool {
        self.buffers.any(|b| *b == buffer)
    }

    pub fn next(&self, age: Option<&mut i32>) -> Sp<dyn IBuffer> {
        let length = self.options.borrow().length;
        if !self.allocator.valid() || length == 0 {
            return Sp::null();
        }

        // the int is promoted to usize (`as usize` sign-extends).
        self.last_acquired
            .set((((self.last_acquired.get() + 1) as usize) % length) as i32);

        let index = self.last_acquired.get() as usize;

        if let Some(age) = age {
            let fresh = match self.fresh.borrow_mut().get_mut(index) {
                Some(flag) => std::mem::replace(flag, false),
                None => false,
            };
            // we always just rotate; a buffer never drawn into before has unknown contents
            *age = if fresh { 0 } else { length as i32 };
        }

        self.buffers.at(index)
    }

    pub fn current_options(&self) -> SwapchainOptions {
        self.options.get()
    }

    pub fn get_allocator(&self) -> Sp<dyn IAllocator> {
        self.allocator.get()
    }

    /// Rolls the buffers back, marking the last consumed as the next valid
    /// (when a commit fails and the buffer in use must not be written).
    pub fn rollback(&self) {
        self.last_acquired.set(self.last_acquired.get() - 1);
        if self.last_acquired.get() < 0 {
            // `options.length - 1` wraps as usize and converts to i32.
            self.last_acquired
                .set(self.options.borrow().length.wrapping_sub(1) as i32);
        }
    }

    fn full_reconfigure(&self, options: &SwapchainOptions) -> bool {
        let allocator = self.allocator.get();
        let mut bfs: Vec<Sp<dyn IBuffer>> = Vec::with_capacity(options.length);

        for _ in 0..options.length {
            let buf = allocator.acquire(
                &AllocatorBufferParams {
                    size: options.size,
                    format: options.format,
                    scanout: options.scanout,
                    cursor: options.cursor,
                    multigpu: options.multigpu,
                },
                self.self_.lock(),
            );
            if !buf.valid() {
                allocator.get_backend().log(
                    BackendLogLevel::Error,
                    "Swapchain: Failed acquiring a buffer",
                );
                return false;
            }
            let attrs = buf.dmabuf();
            allocator.get_backend().log(
                BackendLogLevel::Trace,
                &format!(
                    "Swapchain: Acquired a buffer with format {} and modifier 0x{:x} : {}",
                    fourcc_to_name(attrs.format),
                    attrs.modifier,
                    drm_modifier_to_name(attrs.modifier)
                ),
            );
            bfs.push(buf);
        }

        let count = bfs.len();
        let old = self.buffers.replace(bfs);
        drop(old);
        self.fresh.set(vec![true; count]);

        true
    }

    fn resize(&self, new_size: usize) -> bool {
        if new_size == self.buffers.len() {
            return true;
        }

        if new_size < self.buffers.len() {
            while self.buffers.len() > new_size {
                self.buffers.pop();
            }
            self.fresh.borrow_mut().truncate(new_size);
        } else {
            let allocator = self.allocator.get();
            let options = self.options.get();
            while self.buffers.len() < new_size {
                let buf = allocator.acquire(
                    &AllocatorBufferParams {
                        size: options.size,
                        format: options.format,
                        scanout: options.scanout,
                        cursor: options.cursor,
                        multigpu: options.multigpu,
                    },
                    self.self_.lock(),
                );
                if !buf.valid() {
                    allocator.get_backend().log(
                        BackendLogLevel::Error,
                        "Swapchain: Failed acquiring a buffer",
                    );
                    return false;
                }
                self.buffers.push(buf);
                self.fresh.borrow_mut().push(true);
            }
        }

        true
    }
}
