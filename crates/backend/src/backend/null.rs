// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `NullBackend`; `formats` is the format list.
// `set_cursor` is not part of `IBackendImplementation`; it is an inherent method
// here.

//! The null backend: no outputs, no devices; formats set by the user.

use std::os::fd::RawFd;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};

use crate::allocator::allocator::IAllocator;
use crate::backend::backend::{Backend, BackendType, IBackendImplementation, PollFd};
use crate::backend::misc::DrmFormat;
use crate::buffer::buffer::IBuffer;

/// The null backend.
pub struct NullBackend {
    pub self_: Mut<Wp<NullBackend>>,
    pub(crate) backend: Wp<Backend>,
    pub(crate) formats: Mut<Vec<DrmFormat>>,
}

impl Object for NullBackend {}

impl NullBackend {
    /// Creates the null backend.
    pub fn new(backend: Sp<Backend>) -> NullBackend {
        NullBackend {
            self_: Mut::new(Wp::default()),
            backend: backend.downgrade(),
            formats: Mut::new(Vec::new()),
        }
    }

    pub fn set_formats(&self, fmts: &[DrmFormat]) {
        self.formats.set(fmts.to_vec());
    }

    /// `set_cursor`: not supported.
    pub fn set_cursor(&self, _buffer: Sp<dyn IBuffer>, _hotspot: &Vector2D) -> bool {
        false
    }
}

hyperwm_utils::impl_castable!(NullBackend: dyn IBackendImplementation);

impl IBackendImplementation for NullBackend {
    fn type_(&self) -> BackendType {
        BackendType::Null
    }

    fn start(&self) -> bool {
        true
    }

    fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        Vec::new()
    }

    fn drm_fd(&self) -> RawFd {
        -1
    }

    fn dispatch_events(&self) -> bool {
        true
    }

    fn capabilities(&self) -> u32 {
        0
    }

    fn on_ready(&self) {}

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        for imp in self.backend.pin().get_implementations() {
            if imp.type_() != BackendType::Drm || imp.get_renderable_formats().is_empty() {
                continue;
            }
            return imp.get_renderable_formats();
        }

        self.formats.get()
    }

    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        Vec::new() // No cursor support
    }

    fn create_output(&self, _name: &str) -> bool {
        false
    }

    fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        self.backend.pin().primary_allocator.get()
    }

    fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        vec![self.backend.pin().primary_allocator.get()]
    }

    fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        Wp::default()
    }

    fn drm_render_node_fd(&self) -> RawFd {
        -1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::headless::tests::{FakeImplementation, backend_with, fmt};
    use hyperwm_drm::{DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
    use hyperwm_utils::memory::dynamic_pointer_cast;

    fn fake(
        type_: BackendType,
        render: Vec<DrmFormat>,
        renderable: Vec<DrmFormat>,
    ) -> FakeImplementation {
        FakeImplementation {
            type_,
            render,
            renderable,
        }
    }

    #[test]
    fn drm_renderable_formats_win_over_set_formats() {
        let own = vec![fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_LINEAR])];
        let drm = vec![fmt(DRM_FORMAT_ABGR8888, &[0x0100_0000_0000_0003])];
        let (_backend, null) = backend_with(
            BackendType::Null,
            vec![fake(
                BackendType::Drm,
                vec![fmt(DRM_FORMAT_XRGB8888, &[])],
                drm.clone(),
            )],
        );
        dynamic_pointer_cast::<NullBackend, _>(&null).set_formats(&own);
        assert_eq!(null.get_render_formats(), drm);
    }

    #[test]
    fn drm_without_renderable_formats_falls_back_to_set_formats() {
        let own = vec![fmt(DRM_FORMAT_XRGB8888, &[DRM_FORMAT_MOD_LINEAR])];
        let (_backend, null) = backend_with(
            BackendType::Null,
            vec![fake(
                BackendType::Drm,
                vec![fmt(DRM_FORMAT_ABGR8888, &[1])],
                Vec::new(),
            )],
        );
        dynamic_pointer_cast::<NullBackend, _>(&null).set_formats(&own);
        assert_eq!(null.get_render_formats(), own);
    }

    #[test]
    fn wayland_formats_are_not_consulted() {
        // Unlike the headless backend, the null backend has no Wayland branch.
        let own = vec![fmt(DRM_FORMAT_XRGB8888, &[2])];
        let (_backend, null) = backend_with(
            BackendType::Null,
            vec![fake(
                BackendType::Wayland,
                vec![fmt(DRM_FORMAT_ABGR8888, &[8])],
                vec![fmt(DRM_FORMAT_ABGR8888, &[8])],
            )],
        );
        dynamic_pointer_cast::<NullBackend, _>(&null).set_formats(&own);
        assert_eq!(null.get_render_formats(), own);
    }

    #[test]
    fn a_later_drm_with_formats_is_found() {
        let drm = vec![fmt(DRM_FORMAT_ABGR8888, &[4])];
        let (_backend, null) = backend_with(
            BackendType::Null,
            vec![
                fake(BackendType::Drm, Vec::new(), Vec::new()),
                fake(BackendType::Drm, Vec::new(), drm.clone()),
            ],
        );
        assert_eq!(null.get_render_formats(), drm);
    }
}
