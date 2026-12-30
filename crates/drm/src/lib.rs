//! DRM/KMS layer for HyperWM: the libdrm API subset the backend uses, on the kernel uapi.
//!
//! libdrm (MIT) is reimplemented directly on the kernel's DRM ioctls
//! (`include/uapi/drm`, MIT), without libdrm or libudev. Function names are
//! libdrm's in snake_case (`drmModeGetResources` is [`drm_mode_get_resources`])
//! so that the backend's call sites read like the C API. Conventions:
//!
//! - file descriptors are `impl AsFd`;
//! - a C function returning a pointer (NULL on failure) or a negative errno
//!   returns [`std::io::Result`]; the `drmModeFree*` / `drmFree*` functions do
//!   not exist because the returned values own their memory;
//! - `void *user_data` is `u64`.
//!
//! Names that differ from the mechanical `drmFooBar` -> `drm_foo_bar` /
//! `DrmFooBar` mapping, because the kernel structure of the same name is also
//! exported: `drmModeCrtc` is [`DrmModeCrtcInfo`], `drmVersion` is
//! [`DrmVersionInfo`], `drmModePropertyEnum` is [`DrmModePropertyEnumInfo`];
//! the kernel's `struct drm_mode_crtc` is [`DrmModeCrtc`]. `drmModeLesseeList`
//! is a plain `Vec<u32>`, and `drmModeGetPlane`'s deprecated fields are left
//! out.
//!
//! The device functions ([`drm_get_device2`] and friends) read sysfs and the
//! node names under `/dev/dri`; each has an `_in` variant taking
//! [`DrmRoots`] for tests on a synthetic tree. Nothing here opens a device by
//! itself.
//!
//! In-process devices (the mock DRM device of `hyperwm-drm-mock`) register a
//! [`DrmDeviceHook`] for their fds ([`hook`]); every ioctl, mmap and device
//! lookup on such an fd is served by the hook instead of the kernel.
//!
//! Sources: libdrm `xf86drm.h`, `xf86drmMode.h` (see `LICENSES/libdrm-MIT.txt`)
//! and the kernel uapi headers (see `LICENSES/linux-drm-uapi-MIT.txt`).

// libdrm's signatures are ported one to one, and several take many arguments.
#![allow(clippy::too_many_arguments)]

pub mod device;
pub mod event;
pub mod fourcc;
pub mod hook;
pub mod ioctl;
pub mod mmap;
pub mod syncobj;
pub mod uapi;
pub mod xf86drm;
pub mod xf86drm_mode;

pub use device::*;
pub use event::*;
pub use fourcc::*;
pub use hook::{DrmDeviceHook, DrmHookRegistration, drm_hook_lookup, drm_hook_register};
pub use ioctl::{drm_ioctl, drm_ioctl_noarg};
pub use mmap::{DrmMapping, drm_mmap};
pub use syncobj::*;
pub use uapi::*;
pub use xf86drm::{
    DrmVersionInfo, drm_auth_magic, drm_close_buffer_handle, drm_crtc_get_sequence,
    drm_crtc_queue_sequence, drm_drop_master, drm_get_cap, drm_get_magic, drm_get_version,
    drm_is_kms, drm_is_master, drm_prime_fd_to_handle, drm_prime_handle_to_fd, drm_set_client_cap,
    drm_set_master, drm_wait_vblank,
};
pub use xf86drm_mode::*;
