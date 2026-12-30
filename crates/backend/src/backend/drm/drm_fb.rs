// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// `drop_` stands for dropping the framebuffer (an inherent `drop` would read as
// `Drop::drop`).
// The constructor captures `this` (the buffer's destroy listener), so `DrmFb` is
// built with make_shared_cyclic and keeps a weak `self_` for `reimport`.

//! Buffers imported into KMS as framebuffers.

use hyperwm_drm::{
    DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_MODE_FB_MODIFIERS, drm_close_buffer_handle,
    drm_mode_add_fb2, drm_mode_add_fb2_with_modifiers, drm_mode_close_fb, drm_mode_rm_fb,
    drm_prime_fd_to_handle,
};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::upcast;

use crate::allocator::drm_dumb::strerror;
use crate::backend::backend::BackendLogLevel;
use crate::backend::drm::drm::{
    DrmBackend, DrmBufferAttachment, DrmBufferUnimportable, DrmFb, DrmFbListeners,
};
use crate::buffer::buffer::IBuffer;
use crate::misc::attachment::IAttachment;
use crate::utils::format_utils::{drm_modifier_to_name, fourcc_to_name};
use crate::utils::shared::borrow_fd;

impl Object for DrmFb {
    fn destructor(&self) {
        self.drop_();
    }
}

/// An `EBADF` for a negative fd (passing `-1` on to libdrm would fail the same way).
fn ebadf() -> std::io::Error {
    std::io::Error::from_raw_os_error(rustix::io::Errno::BADF.raw_os_error())
}

impl DrmFb {
    /// `create`: the framebuffer of `buffer` (reused from its attachment when
    /// present); `is_new` tells whether it was imported now.
    pub fn create(
        buffer: Sp<dyn IBuffer>,
        backend: Wp<DrmBackend>,
        mut is_new: Option<&mut bool>,
    ) -> Sp<DrmFb> {
        let mut fb: Sp<DrmFb> = Sp::null();

        if let Some(is_new) = is_new.as_deref_mut() {
            *is_new = true;
        }

        let at = buffer
            .buffer_base()
            .attachments
            .get::<DrmBufferAttachment>();
        if at.valid() {
            fb = at.fb.clone();
            crate::backend_trace! {
                backend.pin().log(BackendLogLevel::Trace, &format!("drm: CDRMFB: buffer has drmfb attachment with fb {:x}", fb.addr()));
            }
        }

        if fb.valid() {
            if let Some(is_new) = is_new {
                *is_new = false;
            }
            return fb;
        }

        fb = make_shared_cyclic(|this| DrmFb::new(this, buffer.clone(), backend));

        if fb.id.get() == 0 {
            return Sp::null();
        }

        buffer.buffer_base().attachments.add(upcast!(
            make_shared(DrmBufferAttachment::new(fb.clone())),
            dyn IAttachment
        ));

        fb
    }

    /// Creates the drmfb.
    pub(crate) fn new(this: &Wp<DrmFb>, buffer: Sp<dyn IBuffer>, backend: Wp<DrmBackend>) -> DrmFb {
        let s = DrmFb {
            id: Mut::new(0),
            buffer: Mut::new(buffer.downgrade()),
            backend: Mut::new(backend),
            bo_handles: Mut::new([0, 0, 0, 0]),
            dead: Mut::new(false),
            dropped: Mut::new(false),
            handles_closed: Mut::new(false),
            listeners: Mut::new(DrmFbListeners {
                destroy_buffer: Sp::default(),
            }),
            self_: Mut::new(this.clone()),
        };
        s.import();
        s
    }

    pub(crate) fn import(&self) {
        let buffer = self.buffer.get();
        let backend = self.backend.get();
        let attrs = buffer.pin().dmabuf();
        if !attrs.success {
            backend.pin().backend.pin().log(
                BackendLogLevel::Error,
                "drm: Buffer submitted has no dmabuf or a drm handle",
            );
            return;
        }

        if buffer
            .pin()
            .buffer_base()
            .attachments
            .has::<DrmBufferUnimportable>()
        {
            backend.pin().backend.pin().log(
                BackendLogLevel::Error,
                "drm: Buffer submitted is unimportable",
            );
            return;
        }

        // TODO: check format
        for i in 0..attrs.planes.max(0) as usize {
            let gpu_fd = backend.pin().gpu.pin().fd.get();
            let ret = match (borrow_fd(gpu_fd), borrow_fd(attrs.fds[i])) {
                (Some(fd), Some(prime_fd)) => drm_prime_fd_to_handle(fd, prime_fd),
                _ => Err(ebadf()),
            };
            match ret {
                Ok(handle) => self.bo_handles.borrow_mut()[i] = handle,
                Err(_) => {
                    backend
                        .pin()
                        .backend
                        .pin()
                        .log(BackendLogLevel::Error, "drm: drmPrimeFDToHandle failed");
                    self.drop_();
                    return;
                }
            }

            crate::backend_trace! {
                backend.pin().backend.pin().log(
                    BackendLogLevel::Trace,
                    &format!("drm: CDRMFB: plane {} has fd {}, got handle {}", i, attrs.fds[i], self.bo_handles.borrow()[i]),
                );
            }
        }

        self.id.set(self.submit_buffer());

        if self.id.get() == 0 {
            backend.pin().backend.pin().log(
                BackendLogLevel::Error,
                "drm: Failed to submit a buffer to KMS",
            );
            buffer
                .pin()
                .buffer_base()
                .attachments
                .add(upcast!(make_shared(DrmBufferUnimportable), dyn IAttachment));
            self.drop_();
            return;
        }

        crate::backend_trace! {
            backend.pin().backend.pin().log(BackendLogLevel::Trace, &format!("drm: new buffer {}", self.id.get()));
        }

        self.close_handles();

        let this = self.self_.get();
        let listener = buffer.pin().buffer_base().events.destroy.listen(move |_| {
            let this = this.pin();
            this.drop_();
            this.dead.set(true);
            this.id.set(0);
            this.bo_handles.set([0, 0, 0, 0]);
        });
        let old = std::mem::replace(&mut self.listeners.borrow_mut().destroy_buffer, listener);
        drop(old);
    }

    /// Re-imports the buffer into KMS. Essentially drop and import.
    pub fn reimport(&self) {
        self.drop_();
        self.dropped.set(false);
        self.handles_closed.set(false);
        self.bo_handles.set([0, 0, 0, 0]);

        self.import();
    }

    pub fn close_handles(&self) {
        if self.handles_closed.get() {
            return;
        }

        self.handles_closed.set(true);

        let handles = self.bo_handles.get();
        let backend = self.backend.get();

        for i in 0..4 {
            if handles[i] == 0 {
                continue;
            }

            let exists = (0..i).any(|j| handles[i] == handles[j]);
            if exists {
                continue;
            }

            let gpu_fd = backend.pin().gpu.pin().fd.get();
            let closed = borrow_fd(gpu_fd)
                .ok_or_else(ebadf)
                .and_then(|fd| drm_close_buffer_handle(fd, handles[i]));
            if closed.is_err() {
                backend
                    .pin()
                    .backend
                    .pin()
                    .log(BackendLogLevel::Error, "drm: drmCloseBufferHandle failed");
            }
        }

        self.bo_handles.set([0, 0, 0, 0]);
    }

    /// Drops the buffer from KMS.
    pub fn drop_(&self) {
        if self.dropped.get() {
            return;
        }

        self.dropped.set(true);

        self.close_handles();

        if self.id.get() == 0 {
            return;
        }

        let backend = self.backend.get();

        crate::backend_trace! {
            backend.pin().backend.pin().log(BackendLogLevel::Trace, &format!("drm: dropping buffer {}", self.id.get()));
        }

        let gpu_fd = backend.pin().gpu.pin().fd.get();
        let id = self.id.get();
        let mut ret = borrow_fd(gpu_fd)
            .ok_or_else(ebadf)
            .and_then(|fd| drm_mode_close_fb(fd, id));
        if ret
            .as_ref()
            .is_err_and(|e| e.raw_os_error() == Some(rustix::io::Errno::INVAL.raw_os_error()))
        {
            ret = borrow_fd(gpu_fd)
                .ok_or_else(ebadf)
                .and_then(|fd| drm_mode_rm_fb(fd, id));
        }

        if let Err(e) = ret {
            backend.pin().backend.pin().log(
                BackendLogLevel::Error,
                &format!("drm: Failed to close a buffer: {}", strerror(&e)),
            );
        }
    }

    pub(crate) fn submit_buffer(&self) -> u32 {
        let buffer = self.buffer.get();
        let backend = self.backend.get();

        if !buffer.pin().dmabuf().success {
            return 0;
        }

        let attrs = buffer.pin().dmabuf();
        let mut mods: [u64; 4] = [0, 0, 0, 0];
        for m in mods.iter_mut().take(attrs.planes.max(0) as usize) {
            *m = attrs.modifier;
        }

        let gpu_fd = backend.pin().gpu.pin().fd.get();
        let handles = self.bo_handles.get();
        let (width, height) = (attrs.size.x as u32, attrs.size.y as u32);

        if backend.pin().drm_props.borrow().supports_add_fb2_modifiers
            && attrs.modifier != DRM_FORMAT_MOD_INVALID
        {
            crate::backend_trace! {
                backend.pin().backend.pin().log(
                    BackendLogLevel::Trace,
                    &format!(
                        "drm: Using drmModeAddFB2WithModifiers to import buffer into KMS: Size {} with format {} and mod 0x{:x} : {}",
                        attrs.size,
                        fourcc_to_name(attrs.format),
                        attrs.modifier,
                        drm_modifier_to_name(attrs.modifier)
                    ),
                );
            }
            let added = borrow_fd(gpu_fd).ok_or_else(ebadf).and_then(|fd| {
                drm_mode_add_fb2_with_modifiers(
                    fd,
                    width,
                    height,
                    attrs.format,
                    &handles,
                    &attrs.strides,
                    &attrs.offsets,
                    Some(&mods),
                    DRM_MODE_FB_MODIFIERS,
                )
            });
            match added {
                Ok(id) => id,
                Err(_) => {
                    backend.pin().backend.pin().log(
                        BackendLogLevel::Error,
                        "drm: Failed to submit a buffer with drmModeAddFB2WithModifiers",
                    );
                    0
                }
            }
        } else {
            if attrs.modifier != DRM_FORMAT_MOD_INVALID && attrs.modifier != DRM_FORMAT_MOD_LINEAR {
                backend.pin().backend.pin().log(
                    BackendLogLevel::Error,
                    "drm: drmModeAddFB2WithModifiers unsupported and buffer has explicit modifiers",
                );
                return 0;
            }

            crate::backend_trace! {
                backend.pin().backend.pin().log(
                    BackendLogLevel::Trace,
                    &format!(
                        "drm: Using drmModeAddFB2 to import buffer into KMS: Size {} with format {} and mod 0x{:x} : {}",
                        attrs.size,
                        fourcc_to_name(attrs.format),
                        attrs.modifier,
                        drm_modifier_to_name(attrs.modifier)
                    ),
                );
            }

            let added = borrow_fd(gpu_fd).ok_or_else(ebadf).and_then(|fd| {
                drm_mode_add_fb2(
                    fd,
                    width,
                    height,
                    attrs.format,
                    &handles,
                    &attrs.strides,
                    &attrs.offsets,
                    0,
                )
            });
            match added {
                Ok(id) => id,
                Err(_) => {
                    backend.pin().backend.pin().log(
                        BackendLogLevel::Error,
                        "drm: Failed to submit a buffer with drmModeAddFB2",
                    );
                    0
                }
            }
        }
    }
}

impl DrmBufferAttachment {
    pub fn new(fb: Sp<DrmFb>) -> DrmBufferAttachment {
        DrmBufferAttachment { fb }
    }
}
