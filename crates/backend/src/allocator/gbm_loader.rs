// HyperWM (backend-allocator): the libgbm entry points the backend calls,
// resolved from the driver's libgbm.so.1 at run time with libloading (plain
// RTLD_NOW, works with musl and glibc). The function signatures and flag values
// follow Mesa's gbm.h (MIT).

//! Run-time binding of libgbm.
//!
//! Nothing links libgbm: [`GbmLibrary::get`] opens `libgbm.so.1` the first
//! time it is asked for (and only when hyperwm-vulkan's
//! [`driver_policy`](hyperwm_vulkan::testing::driver_policy) is
//! [`System`](hyperwm_vulkan::testing::DriverPolicy::System), so tests never
//! load a GPU driver through it). The library stays loaded for the rest of
//! the process; `dlclose` is never relied on.

use std::ffi::{c_char, c_int, c_uint, c_void};
use std::sync::OnceLock;

use hyperwm_vulkan::testing::{DriverPolicy, driver_policy};

/// The opaque `struct gbm_device`.
#[repr(C)]
pub struct GbmDevice {
    _opaque: [u8; 0],
}

/// The opaque `struct gbm_bo`.
#[repr(C)]
pub struct GbmBo {
    _opaque: [u8; 0],
}

/// `GBM_BO_USE_SCANOUT`: the buffer will be presented to the screen.
pub const GBM_BO_USE_SCANOUT: u32 = 1 << 0;
/// `GBM_BO_USE_CURSOR`: the buffer will be used as a cursor image.
pub const GBM_BO_USE_CURSOR: u32 = 1 << 1;
/// `GBM_BO_USE_RENDERING`: the buffer will be rendered to.
pub const GBM_BO_USE_RENDERING: u32 = 1 << 2;
/// `GBM_BO_USE_WRITE`: the buffer can be written with `gbm_bo_write`.
pub const GBM_BO_USE_WRITE: u32 = 1 << 3;
/// `GBM_BO_USE_LINEAR`: the buffer is linear (no tiling).
pub const GBM_BO_USE_LINEAR: u32 = 1 << 4;

/// `GBM_BO_TRANSFER_READ`: `gbm_bo_map` for reading.
pub const GBM_BO_TRANSFER_READ: u32 = 1 << 0;
/// `GBM_BO_TRANSFER_WRITE`: `gbm_bo_map` for writing.
pub const GBM_BO_TRANSFER_WRITE: u32 = 1 << 1;
/// Map the buffer object for reading and writing.
pub const GBM_BO_TRANSFER_READ_WRITE: u32 = GBM_BO_TRANSFER_READ | GBM_BO_TRANSFER_WRITE;

/// The libgbm name opened by [`GbmLibrary::get`].
pub const LIBGBM_NAME: &str = "libgbm.so.1";

/// The libgbm functions the backend uses (`gbm_create_device`,
/// `gbm_device_destroy`, `gbm_device_get_fd`, `gbm_device_get_backend_name`,
/// `gbm_bo_create`, `gbm_bo_create_with_modifiers`,
/// `gbm_bo_create_with_modifiers2`, `gbm_bo_destroy`,
/// `gbm_bo_get_fd_for_plane`, `gbm_bo_get_modifier`, `gbm_bo_get_offset`,
/// `gbm_bo_get_plane_count`, `gbm_bo_get_stride_for_plane`, `gbm_bo_map`,
/// `gbm_bo_unmap`), loaded once per process.
///
/// Every function pointer is a C function of libgbm: calling one is `unsafe`
/// with gbm.h's contract.
pub struct GbmLibrary {
    _library: libloading::Library,
    pub gbm_create_device: unsafe extern "C" fn(fd: c_int) -> *mut GbmDevice,
    pub gbm_device_destroy: unsafe extern "C" fn(gbm: *mut GbmDevice),
    pub gbm_device_get_fd: unsafe extern "C" fn(gbm: *mut GbmDevice) -> c_int,
    pub gbm_device_get_backend_name: unsafe extern "C" fn(gbm: *mut GbmDevice) -> *const c_char,
    pub gbm_bo_create: unsafe extern "C" fn(
        gbm: *mut GbmDevice,
        width: u32,
        height: u32,
        format: u32,
        flags: u32,
    ) -> *mut GbmBo,
    pub gbm_bo_create_with_modifiers: unsafe extern "C" fn(
        gbm: *mut GbmDevice,
        width: u32,
        height: u32,
        format: u32,
        modifiers: *const u64,
        count: c_uint,
    ) -> *mut GbmBo,
    pub gbm_bo_create_with_modifiers2: unsafe extern "C" fn(
        gbm: *mut GbmDevice,
        width: u32,
        height: u32,
        format: u32,
        modifiers: *const u64,
        count: c_uint,
        flags: u32,
    ) -> *mut GbmBo,
    pub gbm_bo_destroy: unsafe extern "C" fn(bo: *mut GbmBo),
    pub gbm_bo_get_fd_for_plane: unsafe extern "C" fn(bo: *mut GbmBo, plane: c_int) -> c_int,
    pub gbm_bo_get_modifier: unsafe extern "C" fn(bo: *mut GbmBo) -> u64,
    pub gbm_bo_get_offset: unsafe extern "C" fn(bo: *mut GbmBo, plane: c_int) -> u32,
    pub gbm_bo_get_plane_count: unsafe extern "C" fn(bo: *mut GbmBo) -> c_int,
    pub gbm_bo_get_stride_for_plane: unsafe extern "C" fn(bo: *mut GbmBo, plane: c_int) -> u32,
    pub gbm_bo_map: unsafe extern "C" fn(
        bo: *mut GbmBo,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        flags: u32,
        stride: *mut u32,
        map_data: *mut *mut c_void,
    ) -> *mut c_void,
    pub gbm_bo_unmap: unsafe extern "C" fn(bo: *mut GbmBo, map_data: *mut c_void),
}

impl GbmLibrary {
    /// The process-wide library, or `None` when libgbm.so.1 cannot be
    /// opened, lacks one of the functions, or the driver policy is not
    /// `System` (then nothing is opened).
    pub fn get() -> Option<&'static GbmLibrary> {
        if driver_policy() != DriverPolicy::System {
            return None;
        }

        static LIBRARY: OnceLock<Option<GbmLibrary>> = OnceLock::new();
        LIBRARY
            .get_or_init(|| {
                // SAFETY: libgbm's initialisers are safe to run in any
                // process; the library is never unloaded.
                unsafe { GbmLibrary::open(LIBGBM_NAME) }
            })
            .as_ref()
    }

    /// Opens a libgbm by `name` (a soname searched as `dlopen` does, or a
    /// path) and resolves every function; `None` when it cannot be opened or
    /// lacks a function. Ignores the driver policy: [`GbmLibrary::get`] is
    /// the entry point the allocator uses.
    ///
    /// # Safety
    ///
    /// Loading a library runs its initialisers; `name` must be a libgbm (or
    /// a library that does not exist).
    pub unsafe fn open(name: &str) -> Option<GbmLibrary> {
        // A GBM backend can pull in a driver built with initial-exec TLS
        // (NVIDIA's loads libnvidia-*), so keep the static TLS slack linked
        // here too, as the Vulkan loader does.
        hyperwm_vulkan::static_tls::reserve();
        // SAFETY: the caller guarantees that `name` is libgbm.
        let library: libloading::Library = unsafe {
            libloading::os::unix::Library::open(Some(name), libloading::os::unix::RTLD_NOW)
        }
        .ok()?
        .into();

        macro_rules! sym {
            ($name:ident) => {{
                // SAFETY: the field's type is the C signature gbm.h declares for this symbol.
                let symbol =
                    unsafe { library.get(concat!(stringify!($name), "\0").as_bytes()) }.ok()?;
                *symbol
            }};
        }

        Some(GbmLibrary {
            gbm_create_device: sym!(gbm_create_device),
            gbm_device_destroy: sym!(gbm_device_destroy),
            gbm_device_get_fd: sym!(gbm_device_get_fd),
            gbm_device_get_backend_name: sym!(gbm_device_get_backend_name),
            gbm_bo_create: sym!(gbm_bo_create),
            gbm_bo_create_with_modifiers: sym!(gbm_bo_create_with_modifiers),
            gbm_bo_create_with_modifiers2: sym!(gbm_bo_create_with_modifiers2),
            gbm_bo_destroy: sym!(gbm_bo_destroy),
            gbm_bo_get_fd_for_plane: sym!(gbm_bo_get_fd_for_plane),
            gbm_bo_get_modifier: sym!(gbm_bo_get_modifier),
            gbm_bo_get_offset: sym!(gbm_bo_get_offset),
            gbm_bo_get_plane_count: sym!(gbm_bo_get_plane_count),
            gbm_bo_get_stride_for_plane: sym!(gbm_bo_get_stride_for_plane),
            gbm_bo_map: sym!(gbm_bo_map),
            gbm_bo_unmap: sym!(gbm_bo_unmap),
            _library: library,
        })
    }
}
