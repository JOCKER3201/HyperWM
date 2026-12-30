// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// The allocator of the mGPU setup is the choice of Backend::start:
// `primary_allocator_factory` (tests), else the Vulkan-native allocator, else GBM
// (docs/MAP.md, section 3); the primary allocator is reused when it is GBM or
// Vulkan.

//! Multi-GPU: the secondary GPU's allocator and renderer, and the formats
//! the renderer can import.

use hyperwm_drm::{DRM_FORMAT_MOD_INVALID, DRM_MODE_CONNECTED};
use hyperwm_utils::memory::Sp;

use crate::allocator::allocator::{AllocatorType, IAllocator};
use crate::backend::backend::BackendLogLevel;
use crate::backend::drm::drm::{DrmBackend, DrmFbList, DrmOutput, DrmRendererState};
use crate::backend::drm::renderer::DrmRenderer;
use crate::backend::misc::{DrmFormat, GlFormat};

impl DrmBackend {
    pub(crate) fn should_blit(&self) -> bool {
        self.primary.valid() && self.renderer_required.get()
    }

    pub(crate) fn init_mgpu(&self) -> bool {
        if !self.renderer_required.get() {
            return true;
        }

        let backend = self.backend.get();
        let primary_allocator = backend.pin().primary_allocator.get();
        // the primary allocator is reused when it is one of the native allocators (not only when it is the GBM allocator).
        let primary_is_native = primary_allocator.valid()
            && matches!(
                primary_allocator.type_(),
                AllocatorType::Gbm | AllocatorType::Vulkan
            );
        let new_allocator: Sp<dyn IAllocator> = if self.primary.valid() || !primary_is_native {
            let fd = backend.pin().reopen_drm_node(self.gpu.pin().fd.get(), true);
            let factory = backend
                .pin()
                .options
                .borrow()
                .primary_allocator_factory
                .clone();
            if let Some(factory) = factory {
                factory(fd, backend.clone())
            } else {
                crate::backend::backend::create_native_allocator(fd, backend.clone())
            }
        } else {
            primary_allocator
        };
        self.renderer_state.borrow_mut().allocator = new_allocator;

        if !self.renderer_state.borrow().allocator.valid() {
            backend
                .pin()
                .log(BackendLogLevel::Error, "drm: initMgpu: no allocator");
            return false;
        }

        let gpu = self.gpu.get();
        let render_fd = if gpu.render_node_fd.get() >= 0 {
            gpu.render_node_fd.get()
        } else {
            gpu.fd.get()
        };
        let renderer = DrmRenderer::attempt(backend.lock(), render_fd);
        self.renderer_state.borrow_mut().renderer = renderer.clone();

        if !renderer.valid() {
            backend
                .pin()
                .log(BackendLogLevel::Error, "drm: initMgpu: no renderer");
            return false;
        }

        renderer.self_.set(renderer.downgrade());

        let formats = renderer.formats.get();
        self.build_gl_formats(&formats);

        true
    }

    pub(crate) fn update_secondary_renderer_state(&self, deferred: Option<&mut DrmFbList>) -> bool {
        let backend = self.backend.get();
        if !backend.pin().ready.get() || !self.renderer_required.get() {
            return true;
        }

        let has_state =
            |state: &DrmRendererState| (state.renderer.valid(), state.allocator.valid());

        if !self.primary.valid() {
            let (renderer, allocator) = self.renderer_state.with(has_state);
            if renderer && allocator {
                return true;
            }

            return self.init_mgpu();
        }

        let has_enabled_outputs = self.connectors.any(|c| {
            c.status.get() == DRM_MODE_CONNECTED
                && c.output.with(|o| o.valid() && o.enabled_state.get())
        });

        if has_enabled_outputs {
            let (renderer, allocator) = self.renderer_state.with(has_state);
            if renderer && allocator {
                return true;
            }

            backend.pin().log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Initializing secondary renderer on {}, has enabled outputs",
                    self.gpu.pin().path.get()
                ),
            );
            return self.init_mgpu();
        }

        let (renderer, allocator) = self.renderer_state.with(has_state);
        if !renderer && !allocator {
            return true;
        }

        backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "drm: Deinitializing secondary renderer on {}, no enabled outputs",
                self.gpu.pin().path.get()
            ),
        );

        let mut retired = DrmFbList::new();
        for c in self.connectors.snapshot() {
            c.release_fb_references(Some(&mut retired));

            let output = c.output.get();
            if output.valid() {
                output.release_mgpu_resources();
            }
        }

        let allocator = self.renderer_state.borrow().allocator.clone();
        if allocator.valid() {
            allocator.destroy_buffers();
        }
        drop(allocator);

        let renderer = std::mem::take(&mut self.renderer_state.borrow_mut().renderer);
        drop(renderer);
        let allocator = std::mem::take(&mut self.renderer_state.borrow_mut().allocator);
        drop(allocator);

        if let Some(deferred) = deferred {
            for fb in retired {
                deferred.push(fb);
            }
        } else {
            for fb in &retired {
                if let Some(buffer) = fb.buffer.get().try_pin() {
                    buffer.backend_unpin();
                }
            }
        }

        true
    }

    pub(crate) fn build_gl_formats(&self, fmts: &[GlFormat]) {
        let mut result: Vec<DrmFormat> = Vec::new();

        for fmt in fmts {
            if fmt.external && fmt.modifier != DRM_FORMAT_MOD_INVALID {
                continue;
            }

            if let Some(it) = result.iter_mut().find(|e| fmt.drm_format == e.drm_format) {
                it.modifiers.push(fmt.modifier);
                continue;
            }

            result.push(DrmFormat {
                drm_format: fmt.drm_format,
                modifiers: vec![fmt.modifier],
            });
        }

        self.gl_formats.set(result);
    }
}

impl DrmOutput {
    pub fn release_mgpu_resources(&self) {
        let swapchain = std::mem::take(&mut self.mgpu.borrow_mut().swapchain);
        drop(swapchain);
        let cursor_swapchain = std::mem::take(&mut self.mgpu.borrow_mut().cursor_swapchain);
        drop(cursor_swapchain);

        let swapchain = self.output.swapchain.get();
        if swapchain.valid() {
            let mut options = swapchain.current_options();
            options.length = 0;
            swapchain.reconfigure(&options);
        }
    }
}
