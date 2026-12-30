// libdrm's drmIoctl (xf86drm.c, MIT, see LICENSES/libdrm-MIT.txt) on top of
// rustix's ioctl layer, which picks the right request type for musl and glibc.
//
// PORT: requests on the fd of an in-process device (crate::hook) are served by its hook instead of the kernel.

use std::ffi::c_void;
use std::io;
use std::os::fd::AsFd;

use rustix::io::Errno;
use rustix::ioctl::{self, Ioctl, IoctlOutput, Opcode};

/// An ioctl with a `&mut T` argument.
struct Request<'a, T> {
    opcode: Opcode,
    arg: &'a mut T,
}

// SAFETY: `opcode` and `arg` are supplied together by `drm_ioctl`, whose
// caller guarantees that `T` is the structure the opcode encodes. The kernel
// may modify `*arg` (IS_MUTATING).
unsafe impl<T> Ioctl for Request<'_, T> {
    type Output = ();

    const IS_MUTATING: bool = true;

    fn opcode(&self) -> Opcode {
        self.opcode
    }

    fn as_ptr(&mut self) -> *mut c_void {
        (self.arg as *mut T).cast()
    }

    unsafe fn output_from_ptr(_: IoctlOutput, _: *mut c_void) -> rustix::io::Result<()> {
        Ok(())
    }
}

/// An ioctl without an argument (`_IO`).
struct NoArgRequest {
    opcode: Opcode,
}

// SAFETY: the opcode encodes no data, so no pointer is passed.
unsafe impl Ioctl for NoArgRequest {
    type Output = ();

    const IS_MUTATING: bool = false;

    fn opcode(&self) -> Opcode {
        self.opcode
    }

    fn as_ptr(&mut self) -> *mut c_void {
        std::ptr::null_mut()
    }

    unsafe fn output_from_ptr(_: IoctlOutput, _: *mut c_void) -> rustix::io::Result<()> {
        Ok(())
    }
}

/// Like libdrm's `drmIoctl`: repeats the request while it fails with `EINTR`
/// or `EAGAIN`.
///
/// # Safety
///
/// `T` must be the structure that `request` encodes (the size encoded in the
/// opcode must equal `size_of::<T>()`), and every user pointer inside `arg`
/// must be valid for the kernel to read or write as the request defines.
pub unsafe fn drm_ioctl<T>(fd: impl AsFd, request: Opcode, arg: &mut T) -> io::Result<()> {
    let fd = fd.as_fd();
    // An in-process device (crate::hook) serves the request instead of the kernel.
    if let Some(hook) = crate::hook::drm_hook_lookup(fd) {
        loop {
            // SAFETY: forwarded from the caller; `arg` is the request's structure.
            match unsafe { hook.ioctl(fd, request, (arg as *mut T).cast::<c_void>()) } {
                Ok(()) => return Ok(()),
                Err(Errno::INTR | Errno::AGAIN) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
    loop {
        // SAFETY: forwarded from the caller.
        match unsafe {
            ioctl::ioctl(
                fd,
                Request {
                    opcode: request,
                    arg: &mut *arg,
                },
            )
        } {
            Ok(()) => return Ok(()),
            Err(Errno::INTR | Errno::AGAIN) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}

/// [`drm_ioctl`] for a request without an argument (`DRM_IOCTL_SET_MASTER`,
/// `DRM_IOCTL_DROP_MASTER`).
///
/// # Safety
///
/// `request` must be a DRM ioctl that takes no argument.
pub unsafe fn drm_ioctl_noarg(fd: impl AsFd, request: Opcode) -> io::Result<()> {
    let fd = fd.as_fd();
    // An in-process device (crate::hook) serves the request instead of the kernel.
    if let Some(hook) = crate::hook::drm_hook_lookup(fd) {
        loop {
            // SAFETY: a request without an argument gets a null pointer.
            match unsafe { hook.ioctl(fd, request, std::ptr::null_mut()) } {
                Ok(()) => return Ok(()),
                Err(Errno::INTR | Errno::AGAIN) => continue,
                Err(e) => return Err(e.into()),
            }
        }
    }
    loop {
        // SAFETY: forwarded from the caller.
        match unsafe { ioctl::ioctl(fd, NoArgRequest { opcode: request }) } {
            Ok(()) => return Ok(()),
            Err(Errno::INTR | Errno::AGAIN) => continue,
            Err(e) => return Err(e.into()),
        }
    }
}
