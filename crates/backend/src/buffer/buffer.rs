// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `IBuffer` is a trait; its data members are `BufferBase` (docs/CONVENTIONS.md,
// section 6).
// The buffer capability flags are the `u32` constants `BUFFER_CAPABILITY_*`.
// `begin_data_ptr` returns a raw pointer; it is valid until `end_data_ptr`.

//! Buffers: dmabuf, shm and miscellaneous buffers shared between the
//! compositor and the backend.

use std::os::fd::RawFd;

use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Castable, Mut};
use hyperwm_utils::signal::SignalT;

use crate::misc::attachment::AttachmentManager;

/// No buffer capabilities.
pub const BUFFER_CAPABILITY_NONE: u32 = 0;
/// `BUFFER_CAPABILITY_DATAPTR`: `begin_data_ptr` works.
pub const BUFFER_CAPABILITY_DATAPTR: u32 = 1 << 0;

#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BufferType {
    Dmabuf = 0,
    Shm,
    Misc,
}

/// The dmabuf attributes.
#[derive(Clone, Debug, PartialEq)]
pub struct DmabufAttrs {
    pub success: bool,
    pub size: Vector2D,
    /// fourcc
    pub format: u32,
    pub modifier: u64,
    pub planes: i32,
    pub offsets: [u32; 4],
    pub strides: [u32; 4],
    /// Borrowed from the buffer, which keeps them open.
    pub fds: [RawFd; 4],
}

impl Default for DmabufAttrs {
    fn default() -> Self {
        Self {
            success: false,
            size: Vector2D::default(),
            format: 0,
            modifier: 0,
            planes: 1,
            offsets: [0; 4],
            strides: [0; 4],
            fds: [-1; 4],
        }
    }
}

/// The shm attributes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShmAttrs {
    pub success: bool,
    pub fd: RawFd,
    pub format: u32,
    pub size: Vector2D,
    pub stride: i32,
    pub offset: i64,
}

/// The events of a buffer.
#[derive(Default)]
pub struct BufferEvents {
    pub destroy: SignalT<()>,
    pub backend_release: SignalT<()>,
}

/// The data members of `IBuffer`.
pub struct BufferBase {
    pub size: Mut<Vector2D>,
    pub opaque: Mut<bool>,
    pub locked_by_backend: Mut<bool>,
    pub attachments: AttachmentManager,
    pub events: BufferEvents,
    pub(crate) locks: Mut<i32>,
    pub(crate) backend_pins: Mut<u32>,
}

impl Default for BufferBase {
    fn default() -> Self {
        Self {
            size: Mut::new(Vector2D::default()),
            opaque: Mut::new(false),
            locked_by_backend: Mut::new(false),
            attachments: AttachmentManager::default(),
            events: BufferEvents::default(),
            locks: Mut::new(0),
            backend_pins: Mut::new(0),
        }
    }
}

/// `the IBuffer destructor()`: `attachments.clear()`. Concrete buffers call it last in
/// their `Object::destructor`.
pub fn buffer_base_destructor(base: &BufferBase) {
    base.attachments.clear();
}

/// The buffer interface.
pub trait IBuffer: Castable {
    /// The embedded data members.
    fn buffer_base(&self) -> &BufferBase;

    /// `BUFFER_CAPABILITY_*` bits.
    fn caps(&self) -> u32;
    fn type_(&self) -> BufferType;
    fn update(&self, damage: &Region);
    /// Whether updates to this buffer are synchronous, aka happen over the CPU.
    fn is_synchronous(&self) -> bool;
    fn good(&self) -> bool;

    fn dmabuf(&self) -> DmabufAttrs {
        i_buffer_dmabuf_base(self)
    }

    fn shm(&self) -> ShmAttrs {
        i_buffer_shm_base(self)
    }

    /// (data, format, size)
    fn begin_data_ptr(&self, flags: u32) -> (*mut u8, u32, usize) {
        i_buffer_begin_data_ptr_base(self, flags)
    }

    fn end_data_ptr(&self) {
        i_buffer_end_data_ptr_base(self)
    }

    fn send_release(&self) {
        i_buffer_send_release_base(self)
    }

    fn lock(&self) {
        i_buffer_lock_base(self)
    }

    fn unlock(&self) {
        i_buffer_unlock_base(self)
    }

    fn locked(&self) -> bool {
        i_buffer_locked_base(self)
    }

    /// Never override.
    fn backend_pin(&self) {
        i_buffer_backend_pin(self)
    }

    /// Never override.
    fn backend_unpin(&self) {
        i_buffer_backend_unpin(self)
    }

    /// Never override.
    fn backend_pin_count(&self) -> u32 {
        i_buffer_backend_pin_count(self)
    }
}

pub fn i_buffer_dmabuf_base(_this: &(impl IBuffer + ?Sized)) -> DmabufAttrs {
    DmabufAttrs::default()
}

pub fn i_buffer_shm_base(_this: &(impl IBuffer + ?Sized)) -> ShmAttrs {
    ShmAttrs::default()
}

pub fn i_buffer_begin_data_ptr_base(
    _this: &(impl IBuffer + ?Sized),
    _flags: u32,
) -> (*mut u8, u32, usize) {
    (std::ptr::null_mut(), 0, 0)
}

pub fn i_buffer_end_data_ptr_base(_this: &(impl IBuffer + ?Sized)) {
    // empty
}

pub fn i_buffer_send_release_base(_this: &(impl IBuffer + ?Sized)) {}

pub fn i_buffer_lock_base(this: &(impl IBuffer + ?Sized)) {
    let base = this.buffer_base();
    base.locks.set(base.locks.get() + 1);
}

pub fn i_buffer_unlock_base(this: &(impl IBuffer + ?Sized)) {
    let base = this.buffer_base();
    base.locks.set(base.locks.get() - 1);

    crate::backend_assert!(base.locks.get() >= 0);

    if base.locks.get() <= 0 {
        this.send_release();
    }
}

pub fn i_buffer_locked_base(this: &(impl IBuffer + ?Sized)) -> bool {
    this.buffer_base().locks.get() != 0
}

pub fn i_buffer_backend_pin(this: &(impl IBuffer + ?Sized)) {
    let base = this.buffer_base();
    base.backend_pins.set(base.backend_pins.get() + 1);
    base.locked_by_backend.set(true);
}

pub fn i_buffer_backend_unpin(this: &(impl IBuffer + ?Sized)) {
    let base = this.buffer_base();
    crate::backend_assert!(base.backend_pins.get() > 0);

    if base.backend_pins.get() == 0 {
        return;
    }

    base.backend_pins.set(base.backend_pins.get() - 1);
    if base.backend_pins.get() > 0 {
        return;
    }

    base.locked_by_backend.set(false);
    base.events.backend_release.emit(());
}

pub fn i_buffer_backend_pin_count(this: &(impl IBuffer + ?Sized)) -> u32 {
    this.buffer_base().backend_pins.get()
}
