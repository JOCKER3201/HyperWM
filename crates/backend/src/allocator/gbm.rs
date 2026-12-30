// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// libgbm is opened at run time (`gbm_loader`); it is the primary allocator, with
// the Vulkan allocator behind it (`create_native_allocator`); without
// libgbm.so.1 (or under a test driver policy) `create` logs and returns null.
// The format and modifier selection of a buffer is the function
// `select_modifiers`, shared with the Vulkan allocator; `guess_format_from` is
// public for the same reason.
// The plane fds are `OwnedFd`s (closed first in the destructor); `attrs.fds`
// holds their raw values.

//! GBM buffers through the driver's libgbm, opened at run time.

use std::ffi::{CStr, c_int, c_void};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

use hyperwm_drm::{
    DRM_CAP_PRIME, DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB8888,
    DRM_FORMAT_ARGB2101010, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_FORMAT_XBGR8888, DRM_FORMAT_XBGR2101010, DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010,
    DRM_PRIME_CAP_EXPORT, drm_get_cap, drm_get_device_name_from_fd2,
};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, reinterpret_pointer_cast};

use crate::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use crate::allocator::gbm_loader::{
    GBM_BO_USE_LINEAR, GBM_BO_USE_RENDERING, GBM_BO_USE_SCANOUT, GbmBo, GbmDevice, GbmLibrary,
};
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{Backend, BackendLogLevel, BackendType};
use crate::backend::drm::drm::DrmBackend;
use crate::backend::misc::DrmFormat;
use crate::buffer::buffer::{BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor};
use crate::utils::format_utils::{drm_modifier_to_name, fourcc_to_name};
use crate::utils::shared::{borrow_fd, env_explicitly_disabled};

/// `guess_format_from`: the format a buffer gets when the caller leaves it
/// The DRM format invalid.
pub fn guess_format_from(formats: &[DrmFormat], cursor: bool, scanout: bool) -> DrmFormat {
    if formats.is_empty() {
        return DrmFormat::default();
    }

    if !cursor {
        /*
            Try to find 10bpp formats first, as they offer better color precision.
            For cursors, don't, as these almost never support that.
        */
        if !scanout {
            if let Some(f) = formats.iter().find(|f| {
                f.drm_format == DRM_FORMAT_ARGB2101010 || f.drm_format == DRM_FORMAT_ABGR2101010
            }) {
                return f.clone();
            }
        }

        if let Some(f) = formats.iter().find(|f| {
            f.drm_format == DRM_FORMAT_XRGB2101010 || f.drm_format == DRM_FORMAT_XBGR2101010
        }) {
            return f.clone();
        }
    }

    if !scanout || cursor
    /* don't set opaque for cursor plane */
    {
        if let Some(f) = formats
            .iter()
            .find(|f| f.drm_format == DRM_FORMAT_ARGB8888 || f.drm_format == DRM_FORMAT_ABGR8888)
        {
            return f.clone();
        }
    }

    if let Some(f) = formats
        .iter()
        .find(|f| f.drm_format == DRM_FORMAT_XRGB8888 || f.drm_format == DRM_FORMAT_XBGR8888)
    {
        return f.clone();
    }

    for f in formats {
        let name = fourcc_to_name(f.drm_format);

        /* 10 bpp RGB */
        if name.contains("30") {
            return f.clone();
        }
    }

    for f in formats {
        let name = fourcc_to_name(f.drm_format);

        /* 8 bpp RGB */
        if name.contains("24") {
            return f.clone();
        }
    }

    formats[0].clone()
}

/// The result of [`select_modifiers`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModifierSelection {
    /// `found_format`: the format is in the format list.
    pub found_format: bool,
    /// `explicit_modifiers` after the multi-GPU rules; empty means a
    /// modifier-less (implicit) allocation.
    pub explicit_modifiers: Vec<u64>,
    /// `old_mods`: the modifiers before the multi-GPU rules (the forced
    /// linear blit fallback uses them).
    pub old_mods: Vec<u64>,
    /// `CURSOR`: `cursor && scanout`.
    pub cursor: bool,
    /// `MULTIGPU`: `multigpu && scanout`.
    pub multigpu: bool,
}

/// The modifier selection of a buffer allocation for `format`: the modifiers of the matching entries of
/// `formats`, clipped to `renderable` for regular scanout buffers, then the
/// multi-GPU linear rules (`force_linear_blit` is
/// true unless `HYPERWM_FORCE_LINEAR_BLIT` is `0`). `log` receives the
/// messages the allocator logs (trace messages only under `HYPERWM_BACKEND_TRACE`).
pub fn select_modifiers(
    formats: &[DrmFormat],
    renderable: &[DrmFormat],
    format: u32,
    params: &AllocatorBufferParams,
    force_linear_blit: bool,
    log: &dyn Fn(BackendLogLevel, &str),
) -> ModifierSelection {
    let cursor = params.cursor && params.scanout;
    let multigpu = params.multigpu && params.scanout;

    let mut explicit_modifiers: Vec<u64> = Vec::new();

    let mut found_format = false;
    // check if we can use modifiers. If the requested support has any explicit modifier
    // supported by the primary backend, we can.
    for f in formats {
        if f.drm_format != format {
            continue;
        }

        found_format = true;
        for &m in &f.modifiers {
            if m == DRM_FORMAT_MOD_INVALID {
                continue;
            }

            if !renderable.is_empty() {
                crate::backend_trace! {
                    log(BackendLogLevel::Trace, &format!("GBM: Renderable has {} formats, clipping", renderable.len()));
                }
                if params.scanout && !cursor && !multigpu {
                    // regular scanout plane, check if the format is renderable
                    let Some(rformat) = renderable.iter().find(|e| e.drm_format == f.drm_format)
                    else {
                        crate::backend_trace! {
                            log(BackendLogLevel::Trace, &format!("GBM: Dropping format {} as it's not renderable", fourcc_to_name(f.drm_format)));
                        }
                        break;
                    };

                    if !rformat.modifiers.contains(&m) {
                        crate::backend_trace! {
                            log(BackendLogLevel::Trace, &format!("GBM: Dropping modifier 0x{:x} : {} as it's not renderable", m, drm_modifier_to_name(m)));
                        }
                        continue;
                    }
                }
            }
            explicit_modifiers.push(m);
        }
    }

    if !found_format {
        return ModifierSelection {
            found_format,
            explicit_modifiers,
            old_mods: Vec::new(),
            cursor,
            multigpu,
        };
    }

    let old_mods = explicit_modifiers.clone(); // used in FORCE_LINEAR_BLIT case.
    if multigpu && !force_linear_blit {
        // Try to use the linear format if available for cross-GPU compatibility.
        // However, Nvidia doesn't support linear, so this is a best-effort basis.
        for f in formats {
            // the fourcc is compared with DRM_FORMAT_MOD_LINEAR (0); kept as is.
            if u64::from(f.drm_format) == DRM_FORMAT_MOD_LINEAR {
                log(
                    BackendLogLevel::Debug,
                    "GBM: Buffer is marked as multigpu, using linear format",
                );
                explicit_modifiers = vec![DRM_FORMAT_MOD_LINEAR];
                break;
            }
        }
    } else if multigpu && force_linear_blit {
        // FIXME: Nvidia cannot render to linear buffers. What do?
        // it seems it can import them, but not create? or is it nvidia <-> nvidia thats the trouble?
        // without this blitting on laptops intel/amd <-> nvidia makes eglCreateImageKHR error and
        // fallback to slow cpu copying.

        log(
            BackendLogLevel::Debug,
            "GBM: Buffer is marked as multigpu, forcing linear",
        );
        explicit_modifiers = vec![DRM_FORMAT_MOD_LINEAR];
    }

    ModifierSelection {
        found_format,
        explicit_modifiers,
        old_mods,
        cursor,
        multigpu,
    }
}

/// Whether linear blits are forced for multi-GPU buffers (unless `HYPERWM_FORCE_LINEAR_BLIT` is `0`).
pub(crate) fn force_linear_blit() -> bool {
    static FORCE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FORCE.get_or_init(|| !env_explicitly_disabled("HYPERWM_FORCE_LINEAR_BLIT"))
}

/// The formats a buffer is allocated from:
/// `(FORMATS, RENDERABLE, EXPLICIT_SCANOUT)`.
pub(crate) fn swapchain_formats(
    params: &AllocatorBufferParams,
    swapchain: &Sp<Swapchain>,
    log: &dyn Fn(BackendLogLevel, &str),
) -> (Vec<DrmFormat>, Vec<DrmFormat>) {
    let cursor = params.cursor && params.scanout;
    let multigpu = params.multigpu && params.scanout;
    let explicit_scanout =
        params.scanout && swapchain.current_options().scanout_output.valid() && !params.multigpu;

    crate::backend_trace! {
        log(
            BackendLogLevel::Trace,
            &format!(
                "GBM: Allocating a buffer: size {}, format {}, cursor: {}, multigpu: {}, scanout: {}",
                params.size,
                fourcc_to_name(params.format),
                cursor,
                multigpu,
                params.scanout
            ),
        );
    }

    if explicit_scanout {
        crate::backend_trace! {
            log(
                BackendLogLevel::Trace,
                &format!(
                    "GBM: Explicit scanout output, output has {} explicit formats",
                    swapchain.current_options().scanout_output.pin().get_render_formats().len()
                ),
            );
        }
    }

    let formats = if cursor {
        swapchain.backend_impl.pin().get_cursor_formats()
    } else if explicit_scanout {
        swapchain
            .current_options()
            .scanout_output
            .pin()
            .get_render_formats()
    } else {
        swapchain.backend_impl.pin().get_render_formats()
    };
    let renderable = swapchain.backend_impl.pin().get_renderable_formats();

    crate::backend_trace! {
        log(BackendLogLevel::Trace, &format!("GBM: Available formats: {}", formats.len()));
    }

    (formats, renderable)
}

/// Clears a new scanout buffer with the DRM backend's
/// renderer to avoid uninitialized memory.
pub(crate) fn clear_new_scanout_buffer(
    buffer: &dyn IBuffer,
    params: &AllocatorBufferParams,
    multigpu: bool,
    swapchain: &Sp<Swapchain>,
) {
    if params.scanout && !multigpu && swapchain.backend_impl.pin().type_() == BackendType::Drm {
        // clear the buffer using the DRM renderer to avoid uninitialized mem
        let impl_ = reinterpret_pointer_cast::<DrmBackend, _>(&swapchain.backend_impl.lock());
        let renderer = impl_.renderer_state.borrow().renderer.clone();
        if renderer.valid() {
            renderer.clear_buffer(buffer);
        }
    }
}

/// The GBM buffer.
pub struct GbmBuffer {
    base: BufferBase,
    allocator: Wp<GbmAllocator>,
    library: Option<&'static GbmLibrary>,

    // gbm stuff
    bo: *mut GbmBo,
    bo_buffer: Mut<*mut c_void>,
    gbo_mapping: Mut<*mut c_void>,
    attrs: DmabufAttrs,
    plane_fds: Mut<Vec<OwnedFd>>,
}

impl GbmBuffer {
    /// Creates the GBM buffer.
    fn new(
        params: &AllocatorBufferParams,
        allocator: Wp<GbmAllocator>,
        swapchain: Sp<Swapchain>,
    ) -> GbmBuffer {
        let mut s = GbmBuffer {
            base: BufferBase::default(),
            allocator,
            library: None,
            bo: std::ptr::null_mut(),
            bo_buffer: Mut::new(std::ptr::null_mut()),
            gbo_mapping: Mut::new(std::ptr::null_mut()),
            attrs: DmabufAttrs::default(),
            plane_fds: Mut::new(Vec::new()),
        };

        let Some(allocator) = s.allocator.try_pin() else {
            return s;
        };
        let Some(lib) = allocator.library else {
            return s;
        };
        s.library = Some(lib);
        let device = allocator.gbm_device;
        let log = |level: BackendLogLevel, msg: &str| allocator.backend.pin().log(level, msg);

        s.attrs.size = params.size;
        s.attrs.format = params.format;
        s.base.size.set(s.attrs.size);

        let (formats, renderable) = swapchain_formats(params, &swapchain, &log);

        if s.attrs.format == DRM_FORMAT_INVALID {
            s.attrs.format =
                guess_format_from(&formats, params.cursor && params.scanout, params.scanout)
                    .drm_format;
            if s.attrs.format != DRM_FORMAT_INVALID {
                log(
                    BackendLogLevel::Debug,
                    &format!(
                        "GBM: Automatically selected format {} for new GBM buffer",
                        fourcc_to_name(s.attrs.format)
                    ),
                );
            }
        }

        if s.attrs.format == DRM_FORMAT_INVALID {
            log(
                BackendLogLevel::Error,
                "GBM: Failed to allocate a GBM buffer: no format found",
            );
            return s;
        }

        let force_linear_blit = force_linear_blit();
        let selection = select_modifiers(
            &formats,
            &renderable,
            s.attrs.format,
            params,
            force_linear_blit,
            &log,
        );
        let cursor = selection.cursor;
        let multigpu = selection.multigpu;

        if !selection.found_format {
            log(
                BackendLogLevel::Error,
                &format!(
                    "GBM: Failed to allocate a GBM buffer: format {} isn't supported by primary backend",
                    fourcc_to_name(s.attrs.format)
                ),
            );
            s.bo = std::ptr::null_mut();
            return s;
        }

        let explicit_modifiers = selection.explicit_modifiers;
        let old_mods = selection.old_mods;

        let mut flags = GBM_BO_USE_RENDERING;
        if params.scanout && !multigpu {
            flags |= GBM_BO_USE_SCANOUT;
        }

        let mut modifier = DRM_FORMAT_MOD_INVALID;
        let (width, height) = (s.attrs.size.x as u32, s.attrs.size.y as u32);

        // SAFETY (this block): `device` is the allocator's live gbm device;
        // the modifier slices outlive the calls.
        unsafe {
            if explicit_modifiers.is_empty() {
                log(
                    BackendLogLevel::Warning,
                    "GBM: Using modifier-less allocation",
                );
                s.bo = (lib.gbm_bo_create)(device, width, height, s.attrs.format, flags);
            } else {
                crate::backend_trace! {
                    log(BackendLogLevel::Trace, &format!("GBM: Using modifier-based allocation, modifiers: {}", explicit_modifiers.len()));
                }
                for &m in &explicit_modifiers {
                    crate::backend_trace! {
                        log(BackendLogLevel::Trace, &format!("GBM: | mod 0x{:x} : {}", m, drm_modifier_to_name(m)));
                    }
                }
                s.bo = (lib.gbm_bo_create_with_modifiers2)(
                    device,
                    width,
                    height,
                    s.attrs.format,
                    explicit_modifiers.as_ptr(),
                    explicit_modifiers.len() as u32,
                    flags,
                );

                if s.bo.is_null() && cursor {
                    // allow non-renderable cursor buffer for nvidia
                    log(
                        BackendLogLevel::Error,
                        "GBM: Allocating with modifiers and flags failed, falling back to modifiers without flags",
                    );
                    s.bo = (lib.gbm_bo_create_with_modifiers)(
                        device,
                        width,
                        height,
                        s.attrs.format,
                        explicit_modifiers.as_ptr(),
                        explicit_modifiers.len() as u32,
                    );
                }

                let use_linear =
                    explicit_modifiers.len() == 1 && explicit_modifiers[0] == DRM_FORMAT_MOD_LINEAR;
                if !s.bo.is_null() {
                    modifier = (lib.gbm_bo_get_modifier)(s.bo);
                    if use_linear && modifier == DRM_FORMAT_MOD_INVALID {
                        modifier = DRM_FORMAT_MOD_LINEAR;
                    }
                } else {
                    if use_linear {
                        flags |= GBM_BO_USE_LINEAR;
                        modifier = DRM_FORMAT_MOD_LINEAR;
                        log(
                            BackendLogLevel::Error,
                            "GBM: Allocating with modifiers failed, falling back to modifier-less allocation",
                        );
                    } else {
                        log(
                            BackendLogLevel::Error,
                            "GBM: Allocating with modifiers failed, falling back to implicit",
                        );
                    }
                    s.bo = (lib.gbm_bo_create)(device, width, height, s.attrs.format, flags);
                }
            }

            if multigpu && force_linear_blit {
                // FIXME: most likely nvidia main gpu on multigpu
                if s.bo.is_null() {
                    if old_mods.is_empty() {
                        s.bo = (lib.gbm_bo_create)(
                            device,
                            width,
                            height,
                            s.attrs.format,
                            GBM_BO_USE_RENDERING,
                        );
                    } else {
                        s.bo = (lib.gbm_bo_create_with_modifiers)(
                            device,
                            width,
                            height,
                            s.attrs.format,
                            old_mods.as_ptr(),
                            old_mods.len() as u32,
                        );
                    }

                    if s.bo.is_null() {
                        log(
                            BackendLogLevel::Error,
                            "GBM: Failed to allocate a GBM buffer: bo null",
                        );
                        return s;
                    }

                    modifier = (lib.gbm_bo_get_modifier)(s.bo);
                }
            }

            if s.bo.is_null() {
                log(
                    BackendLogLevel::Error,
                    "GBM: Failed to allocate a GBM buffer: bo null",
                );
                return s;
            }

            s.attrs.planes = (lib.gbm_bo_get_plane_count)(s.bo);
            s.attrs.modifier = modifier;

            let mut fds = Vec::new();
            for i in 0..s.attrs.planes.max(0) as usize {
                s.attrs.strides[i] = (lib.gbm_bo_get_stride_for_plane)(s.bo, i as c_int);
                s.attrs.offsets[i] = (lib.gbm_bo_get_offset)(s.bo, i as c_int);
                s.attrs.fds[i] = (lib.gbm_bo_get_fd_for_plane)(s.bo, i as c_int);

                if s.attrs.fds[i] < 0 {
                    log(
                        BackendLogLevel::Error,
                        &format!("GBM: Failed to query fd for plane {}", i),
                    );
                    drop(fds);
                    s.attrs.planes = 0;
                    return s;
                }
                // SAFETY: gbm_bo_get_fd_for_plane returns a new fd the caller owns.
                fds.push(OwnedFd::from_raw_fd(s.attrs.fds[i]));
            }
            s.plane_fds.set(fds);
        }

        s.attrs.success = true;

        log(
            BackendLogLevel::Debug,
            &format!(
                "GBM: Allocated a new buffer with size {} and format {} with modifier 0x{:x} : {}",
                s.attrs.size,
                fourcc_to_name(s.attrs.format),
                s.attrs.modifier,
                drm_modifier_to_name(s.attrs.modifier)
            ),
        );

        clear_new_scanout_buffer(&s, params, multigpu, &swapchain);

        s
    }
}

impl Object for GbmBuffer {
    /// Releases the resources of the GBM buffer.
    fn destructor(&self) {
        let fds = self.plane_fds.take();
        drop(fds);

        self.base.events.destroy.emit(());
        if !self.bo.is_null() {
            if let Some(lib) = self.library {
                // SAFETY: `bo` is a live buffer object of this library; the mapping belongs to it.
                unsafe {
                    if !self.gbo_mapping.get().is_null() {
                        (lib.gbm_bo_unmap)(self.bo, self.gbo_mapping.get()); // FIXME: is it needed before destroy?
                    }
                    (lib.gbm_bo_destroy)(self.bo);
                }
            }
        }

        buffer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(GbmBuffer: dyn IBuffer);

impl IBuffer for GbmBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    fn caps(&self) -> u32 {
        0
    }

    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }

    fn update(&self, damage: &Region) {
        let _ = damage;
    }

    fn is_synchronous(&self) -> bool {
        false
    }

    fn good(&self) -> bool {
        !self.bo.is_null()
    }

    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }

    fn begin_data_ptr(&self, flags: u32) -> (*mut u8, u32, usize) {
        let mut stride: u32 = 0;
        if !self.bo_buffer.get().is_null() {
            self.allocator.pin().backend.pin().log(
                BackendLogLevel::Error,
                "beginDataPtr is called a second time without calling endDataPtr first. Returning old mapping",
            );
        } else if let Some(lib) = self.library {
            let mut mapping: *mut c_void = std::ptr::null_mut();
            // SAFETY: `bo` is a live buffer object of this library (`begin_data_ptr` is only called on good buffers).
            let buffer = unsafe {
                (lib.gbm_bo_map)(
                    self.bo,
                    0,
                    0,
                    self.attrs.size.x as u32,
                    self.attrs.size.y as u32,
                    flags,
                    &mut stride,
                    &mut mapping,
                )
            };
            self.bo_buffer.set(buffer);
            self.gbo_mapping.set(mapping);
        }

        (
            self.bo_buffer.get() as *mut u8,
            self.attrs.format,
            (stride as f64 * self.attrs.size.y) as usize,
        )
    }

    fn end_data_ptr(&self) {
        if !self.gbo_mapping.get().is_null() {
            if let Some(lib) = self.library {
                // SAFETY: the mapping was made by gbm_bo_map on `bo`.
                unsafe { (lib.gbm_bo_unmap)(self.bo, self.gbo_mapping.get()) };
            }
            self.gbo_mapping.set(std::ptr::null_mut());
            self.bo_buffer.set(std::ptr::null_mut());
        }
    }
}

/// The GBM allocator.
pub struct GbmAllocator {
    pub self_: Mut<Wp<GbmAllocator>>,
    /// a vector purely for tracking (debugging) the buffers and nothing more
    pub(crate) buffers: Mut<Vec<Wp<GbmBuffer>>>,
    pub(crate) fd: RawFd,
    pub(crate) backend: Wp<Backend>,

    // gbm stuff
    pub(crate) library: Option<&'static GbmLibrary>,
    pub(crate) gbm_device: *mut GbmDevice,
    pub(crate) gbm_device_backend_name: String,
    pub(crate) drm_name: String,
}

impl Object for GbmAllocator {
    /// Releases the resources of the GBM allocator.
    fn destructor(&self) {
        if self.gbm_device.is_null() {
            return;
        }
        let Some(lib) = self.library else {
            return;
        };

        // SAFETY: `gbm_device` is the live device created in `new`.
        let fd = unsafe { (lib.gbm_device_get_fd)(self.gbm_device) };
        // SAFETY: as above; nothing uses the device afterwards.
        unsafe { (lib.gbm_device_destroy)(self.gbm_device) };

        if fd < 0 {
            return;
        }

        // SAFETY: the allocator owns the fd it was created with (the backend passes a reopened node).
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
    }
}

impl GbmAllocator {
    /// `create`: null when libgbm cannot be opened or the device fails.
    pub fn create(drmfd: RawFd, backend: Wp<Backend>) -> Sp<GbmAllocator> {
        let capabilities = borrow_fd(drmfd).map(|fd| drm_get_cap(fd, DRM_CAP_PRIME));
        if !matches!(capabilities, Some(Ok(caps)) if caps & DRM_PRIME_CAP_EXPORT != 0) {
            backend.pin().log(
                BackendLogLevel::Error,
                "Cannot create a GBM Allocator: PRIME export is not supported by the gpu.",
            );
            return Sp::null();
        }

        // libgbm is loaded at run time; without it there is no GBM allocator.
        let Some(library) = GbmLibrary::get() else {
            backend.pin().log(
                BackendLogLevel::Error,
                "Cannot create a GBM Allocator: libgbm.so.1 is not available.",
            );
            return Sp::null();
        };

        let allocator = make_shared(GbmAllocator::new(drmfd, backend.clone(), library));

        if allocator.gbm_device.is_null() {
            backend.pin().log(
                BackendLogLevel::Error,
                "Cannot create a GBM Allocator: gbm failed to create a device.",
            );
            return Sp::null();
        }

        backend.pin().log(
            BackendLogLevel::Debug,
            &format!("Created a GBM allocator with drm fd {}", drmfd),
        );

        allocator.self_.set(allocator.downgrade());

        allocator
    }

    /// Creates the GBM allocator.
    fn new(fd: RawFd, backend: Wp<Backend>, library: &'static GbmLibrary) -> GbmAllocator {
        let mut s = GbmAllocator {
            self_: Mut::new(Wp::default()),
            buffers: Mut::new(Vec::new()),
            fd,
            backend,
            library: Some(library),
            // SAFETY: gbm_create_device takes any fd and returns null on failure.
            gbm_device: unsafe { (library.gbm_create_device)(fd) },
            gbm_device_backend_name: String::new(),
            drm_name: String::new(),
        };

        if s.gbm_device.is_null() {
            s.backend.pin().log(
                BackendLogLevel::Error,
                &format!("Couldn't open a GBM device at fd {}", fd),
            );
            return s;
        }

        // SAFETY: the device is live; libgbm returns a static NUL-terminated name.
        let name = unsafe { (library.gbm_device_get_backend_name)(s.gbm_device) };
        if !name.is_null() {
            // SAFETY: checked non-null above; the string is NUL-terminated.
            s.gbm_device_backend_name = unsafe { CStr::from_ptr(name) }
                .to_string_lossy()
                .into_owned();
        }
        // a failed lookup leaves the name empty (a NULL name is not read).
        s.drm_name = borrow_fd(fd)
            .and_then(|f| drm_get_device_name_from_fd2(f).ok())
            .unwrap_or_default();

        s
    }

    /// The name libgbm reports for its backend (`gbm_device_get_backend_name`).
    pub fn gbm_device_backend_name(&self) -> &str {
        &self.gbm_device_backend_name
    }

    /// The DRM device name of the allocator's fd.
    pub fn drm_name(&self) -> &str {
        &self.drm_name
    }
}

hyperwm_utils::impl_castable!(GbmAllocator: dyn IAllocator);

impl IAllocator for GbmAllocator {
    fn acquire(&self, params: &AllocatorBufferParams, swapchain: Sp<Swapchain>) -> Sp<dyn IBuffer> {
        if params.size.x < 1.0 || params.size.y < 1.0 {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "Couldn't allocate a gbm buffer with invalid size {}",
                    params.size
                ),
            );
            return Sp::null();
        }

        let new_buffer = make_shared(GbmBuffer::new(params, self.self_.get(), swapchain));

        if !new_buffer.good() {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "Couldn't allocate a gbm buffer with size {} and format {}",
                    params.size,
                    fourcc_to_name(params.format)
                ),
            );
            return Sp::null();
        }

        self.buffers.push(new_buffer.downgrade());
        self.buffers.erase_if(|b| b.expired());
        hyperwm_utils::upcast!(new_buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> RawFd {
        self.fd
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::Gbm
    }

    fn destroy_buffers(&self) {
        self.buffers.with_mut(|buffers| {
            for buf in buffers.iter_mut() {
                buf.reset();
            }
        });
    }
}
