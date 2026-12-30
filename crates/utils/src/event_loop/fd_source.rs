// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The owning loop is a `Mut<Wp<EventLoop>>`; null means removed. The callback is
// an `Rc<dyn Fn(&dyn IFdSource, FdEventMask)>` and cannot be empty
// (docs/CONVENTIONS.md section 4). `fd()` returns a `Ref` into the source's
// descriptor slot; drop it before calling anything that can remove the source.

use std::cell::Ref;
use std::rc::Rc;

use super::event_loop::EventLoop;
use super::event_mask::{EventMask, FdEventMask};
use crate::impl_castable;
use crate::memory::{Castable, Mut, Object, Wp};
use crate::os::FileDescriptor;

pub type FdCallback = Rc<dyn Fn(&dyn IFdSource, FdEventMask)>;

pub trait IFdSource: Castable {
    /// HUP and ERROR are reported while enabled and cannot be requested in mask.
    /// An empty mask disables the source completely.
    fn set_mask(&self, mask: FdEventMask) -> Result<(), String>;
    fn remove(&self);
    fn fd(&self) -> Ref<'_, FileDescriptor>;
}

pub struct FdSource {
    loop_: Mut<Wp<EventLoop>>,
    id: usize,
    fd: Mut<FileDescriptor>,
    mask: Mut<FdEventMask>,
    callback: Mut<Option<FdCallback>>,
}

impl FdSource {
    pub fn new(
        loop_: Wp<EventLoop>,
        id: usize,
        fd: FileDescriptor,
        mask: FdEventMask,
        callback: FdCallback,
    ) -> Self {
        Self {
            loop_: Mut::new(loop_),
            id,
            fd: Mut::new(fd),
            mask: Mut::new(mask),
            callback: Mut::new(Some(callback)),
        }
    }

    pub fn mask(&self) -> FdEventMask {
        self.mask.get()
    }

    pub fn id(&self) -> usize {
        self.id
    }

    pub fn removed(&self) -> bool {
        !self.loop_.valid()
    }

    pub fn call(&self, events: FdEventMask) {
        let callback = self.callback.get();
        if let Some(callback) = callback {
            callback(self, events);
        }
    }

    pub fn detach(&self) {
        self.loop_.reset();
        self.callback.set(None);
        self.mask.set(EventMask::Empty.into());
        self.fd.borrow_mut().reset();
    }
}

impl IFdSource for FdSource {
    fn set_mask(&self, mask: FdEventMask) -> Result<(), String> {
        let Some(loop_) = self.loop_.try_pin() else {
            return Err("file descriptor source has been removed".to_string());
        };

        let result = loop_.update_source_mask(self, mask);
        if result.is_ok() {
            self.mask.set(mask);
        }
        result
    }

    fn remove(&self) {
        if let Some(loop_) = self.loop_.try_pin() {
            loop_.remove_source(self);
        }
    }

    fn fd(&self) -> Ref<'_, FileDescriptor> {
        self.fd.borrow()
    }
}

impl Object for FdSource {}
impl_castable!(FdSource: dyn IFdSource);
