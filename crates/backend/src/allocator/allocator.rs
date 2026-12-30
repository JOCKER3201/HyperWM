// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The allocator type gains `Vulkan` for the Vulkan-native dmabuf allocator
// (docs/MAP.md, section 3).

//! The allocator interface.

use std::os::fd::RawFd;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Sp};

use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::Backend;
use crate::buffer::buffer::IBuffer;

/// The allocator buffer params.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AllocatorBufferParams {
    pub size: Vector2D,
    /// `DRM_FORMAT_INVALID` lets the allocator choose.
    pub format: u32,
    pub scanout: bool,
    pub cursor: bool,
    pub multigpu: bool,
}

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AllocatorType {
    Gbm = 0,
    DrmDumb,
    /// HyperWM: Vulkan images exported as dmabufs.
    Vulkan,
}

/// The allocator interface.
pub trait IAllocator: Castable {
    fn acquire(&self, params: &AllocatorBufferParams, swapchain: Sp<Swapchain>) -> Sp<dyn IBuffer>;
    fn get_backend(&self) -> Sp<Backend>;
    fn drm_fd(&self) -> RawFd;
    fn type_(&self) -> AllocatorType;

    fn destroy_buffers(&self) {
        i_allocator_destroy_buffers_base(self)
    }
}

/// Destroying buffers: nothing to do in the base.
pub fn i_allocator_destroy_buffers_base(this: &(impl IAllocator + ?Sized)) {
    let _ = this;
}
