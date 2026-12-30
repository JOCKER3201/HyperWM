// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit nested-backend; docs/PICTURE.md
// section "The nested Wayland backend".
//
// The Wayland client side is HyperTK's (hypertk-wayland-client and the client
// bindings of hypertk-protocols: `wayland`, `xdg_shell`, `linux_dmabuf_v1`);
// libwayland-client and wayland-* crates are not used. The display is a
// `Connection`, and the protocol wrappers are the generated `Cc*` wrappers held
// in `Sp`.
// The backend, output, keyboard, pointer and buffer are `WaylandBackend`,
// `WaylandOutput`, `WaylandKeyboard`, `WaylandPointer` and `WaylandBuffer`; the
// output's, keyboard's and pointer's data members are the embedded bases
// (docs/CONVENTIONS.md, section 6).
// A request that cannot create its object (the connection is dead) yields `None`
// instead of a wrapper around a null proxy; the wrapper fields stay null and are
// checked where the resource is used.
// The host connection comes from `BackendOptions::wayland_connect` when set
// (tests); otherwise `Connection::connect(None)` connects to the default host
// display.
// The render node named by the host is opened through the session environment's
// `open_node`, and the device lookup by device id looks in its `drm_roots`, so
// that tests use the mock DRM device.
// The cursor's shm file is a memfd (`memfd_create`) instead of a randomly named
// `shm_open` file that is unlinked at once; the pixels are written with `pwrite`
// instead of `mmap` + `memcpy`.
//
// Weak points of the protocol handling, decided by this unit (docs/PICTURE.md
// section 4.15 leaves them open):
//   - binding: each global is bound at the lower of the host's version and the
//     backend's, and a host below the version this file needs (wl_compositor 4
//     for `damage_buffer`, zwp_linux_dmabuf_v1 4 for `get_default_feedback`)
//     counts as missing, instead of a protocol error;
//   - dmabuf tranches: the render and cursor formats are the formats of the
//     tranches whose target device is the main device (the host's renderer),
//     falling back to the whole format table when the host sent no such tranche;
//     the table's fd is closed;
//   - errors: a `main_device` array of the wrong size or a device without nodes
//     is logged and ignored instead of asserting;
//   - host disconnect: a fatal connection error (hang-up, protocol error) is
//     logged once, every output is destroyed, the input devices are removed, the
//     poll fd is withdrawn (`poll_fds_changed`) and dispatching stops, instead of
//     spinning on the dead fd.

//! The nested Wayland backend: every output is an `xdg_toplevel` window on a
//! host compositor, rendered into dmabufs the host imports; the host's frame
//! callbacks pace the frames, and its seat's keyboard and pointer are
//! forwarded as input devices.

use std::io;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::rc::Rc;

use hypertk_protocols::{linux_dmabuf_v1, wayland, xdg_shell};
use hypertk_wayland_client::{Connection, Fixed, Interface, Proxy};
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_XRGB8888, DRM_NODE_PRIMARY,
    DRM_NODE_RENDER, drm_get_device_from_dev_id_in, drm_get_format_modifier_name,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::allocator::allocator::IAllocator;
use crate::allocator::swapchain::{Swapchain, SwapchainOptions};
use crate::backend::backend::{
    BACKEND_CAPABILITY_POINTER, Backend, BackendLogLevel, BackendType, IBackendImplementation,
    IdleFn, PollFd, make_idle_fn,
};
use crate::backend::frame_scheduler::{FrameRunningGuard, FrameScheduler};
use crate::backend::misc::DrmFormat;
use crate::backend_trace;
use crate::buffer::buffer::IBuffer;
use crate::input::{
    IKeyboard, IPointer, KeyboardBase, KeyboardKeyEvent, KeyboardModifiersEvent, PointerAxis,
    PointerAxisEvent, PointerBase, PointerButtonEvent, PointerWarpEvent, keyboard_base_destructor,
    pointer_base_destructor,
};
use crate::output::output::{
    IOutput, OUTPUT_STATE_BUFFER, OutputBase, OutputMode, PresentEvent, ScheduleFrameReason,
    StateEvent, output_base_destructor,
};
use crate::utils::format_utils::fourcc_to_name;
use crate::utils::shared::{borrow_fd, steady_now};

/// The versions of the globals the backend binds (the registry handler).
const WL_SEAT_VERSION: u32 = 9;
const XDG_WM_BASE_VERSION: u32 = 6;
const WL_COMPOSITOR_VERSION: u32 = 6;
const WL_SHM_VERSION: u32 = 1;
const ZWP_LINUX_DMABUF_V1_VERSION: u32 = 4;

/// One entry of the dmabuf feedback format table: `u32` fourcc, 4 bytes of
/// padding, `u64` modifier (16 bytes).
const FORMAT_TABLE_ENTRY_SIZE: usize = 16;

/// `open_exclusive_shm` + `allocate_shm_file`: an anonymous file of `len` bytes.
// a memfd replaces the named `shm_open` loop and its `shm_unlink`; both give an unnamed file.
fn allocate_shm_file(len: usize) -> Option<OwnedFd> {
    let fd = rustix::fs::memfd_create("hyperwm-backend", rustix::fs::MemfdFlags::CLOEXEC).ok()?;

    let mut ret;
    loop {
        ret = rustix::fs::ftruncate(&fd, len as u64);
        if ret != Err(rustix::io::Errno::INTR) {
            break;
        }
    }

    if ret.is_err() {
        return None;
    }

    Some(fd)
}

pub fn shm_format_from_drm(drm_format: u32) -> wayland::WlShmFormat {
    match drm_format {
        DRM_FORMAT_XRGB8888 => wayland::WlShmFormat::XRGB8888,
        DRM_FORMAT_ARGB8888 => wayland::WlShmFormat::ARGB8888,
        _ => wayland::WlShmFormat(drm_format),
    }
}

/// Splits a modifier into the `modifier_hi`/`modifier_lo` pair of
/// `zwp_linux_buffer_params_v1.add`.
fn modifier_halves(modifier: u64) -> (u32, u32) {
    ((modifier >> 32) as u32, (modifier & 0xFFFF_FFFF) as u32)
}

/// Parses a dmabuf feedback format table (16-byte entries).
pub fn parse_format_table(table: &[u8]) -> Vec<(u32, u64)> {
    table
        .as_chunks::<FORMAT_TABLE_ENTRY_SIZE>()
        .0
        .iter()
        .map(|entry| {
            let mut format = [0u8; 4];
            format.copy_from_slice(&entry[0..4]);
            let mut modifier = [0u8; 8];
            modifier.copy_from_slice(&entry[8..16]);
            (u32::from_ne_bytes(format), u64::from_ne_bytes(modifier))
        })
        .collect()
}

/// Merges one table entry into a format list: one `DrmFormat` per fourcc,
/// in table order, modifiers appended (the format table handler).
fn merge_format(formats: &mut Vec<DrmFormat>, drm_format: u32, modifier: u64) {
    match formats.iter_mut().find(|e| e.drm_format == drm_format) {
        None => formats.push(DrmFormat {
            drm_format,
            modifiers: vec![modifier],
        }),
        Some(it) => it.modifiers.push(modifier),
    }
}

/// A `dev_t` sent as a `wl_array` (`main_device`, `tranche_target_device`).
fn dev_from_array(array: &[u8]) -> Option<u64> {
    if array.len() != std::mem::size_of::<rustix::fs::Dev>() {
        return None;
    }
    let mut device = [0u8; 8];
    device.copy_from_slice(array);
    Some(u64::from_ne_bytes(device))
}

/// The time of the steady clock in milliseconds, truncated as
fn steady_ms() -> u32 {
    steady_now().as_millis() as u32
}

// ---------------------------------------------------------------- buffer

/// The wayland state of the wayland buffer.
#[derive(Default)]
struct BufferWaylandState {
    buffer: Sp<wayland::CcWlBuffer>,
}

/// `WaylandBuffer`: the host's `wl_buffer` of one swapchain buffer.
pub struct WaylandBuffer {
    pub pending_release: Mut<bool>,

    wayland_state: BufferWaylandState,

    buffer: Wp<dyn IBuffer>,
    backend: Wp<WaylandBackend>,
}

impl WaylandBuffer {
    /// Creates the wayland buffer.
    fn new(this: &Wp<WaylandBuffer>, buffer: Sp<dyn IBuffer>, backend: Wp<WaylandBackend>) -> Self {
        let mut s = WaylandBuffer {
            pending_release: Mut::new(false),
            wayland_state: BufferWaylandState::default(),
            buffer: buffer.downgrade(),
            backend,
        };

        let b = s.backend.pin();
        let dmabuf = b.wayland_state.borrow().dmabuf.clone();
        let params = match dmabuf.send_create_params() {
            Some(proxy) => linux_dmabuf_v1::CcZwpLinuxBufferParamsV1::new(proxy),
            None => {
                b.backend.pin().log(
                    BackendLogLevel::Error,
                    "WaylandBuffer: failed to query params",
                );
                return s;
            }
        };

        let attrs = buffer.dmabuf();

        for i in 0..attrs.planes.clamp(0, 4) as usize {
            let (hi, lo) = modifier_halves(attrs.modifier);
            match borrow_fd(attrs.fds[i]) {
                Some(fd) => {
                    params.send_add(fd, i as u32, attrs.offsets[i], attrs.strides[i], hi, lo)
                }
                // libwayland fails the whole display on marshalling fd -1; the plane is skipped with a log line and the host rejects the incomplete set.
                None => b.backend.pin().log(
                    BackendLogLevel::Error,
                    &format!("WaylandBuffer: plane {} has no fd", i),
                ),
            }
        }

        if let Some(proxy) = params.send_create_immed(
            attrs.size.x as i32,
            attrs.size.y as i32,
            attrs.format,
            linux_dmabuf_v1::ZwpLinuxBufferParamsV1Flags(0),
        ) {
            s.wayland_state.buffer = wayland::CcWlBuffer::new(proxy);
        }

        if s.wayland_state.buffer.valid() {
            let this = this.clone();
            s.wayland_state.buffer.set_release(move |_r| {
                if let Some(this) = this.try_pin() {
                    this.pending_release.set(false);
                }
            });
        }

        params.send_destroy();

        drop(b);
        s
    }

    pub fn good(&self) -> bool {
        self.wayland_state.buffer.valid() && self.wayland_state.buffer.resource().is_some()
    }

    /// The buffer this `wl_buffer` shows.
    pub fn buffer(&self) -> Wp<dyn IBuffer> {
        self.buffer.clone()
    }
}

impl Object for WaylandBuffer {
    /// Releases the resources of the wayland buffer.
    fn destructor(&self) {
        if self.wayland_state.buffer.valid() && self.wayland_state.buffer.resource().is_some() {
            self.wayland_state.buffer.send_destroy();
        }
    }
}

hyperwm_utils::impl_castable!(WaylandBuffer);

// ---------------------------------------------------------------- output

/// The cursor state of the wayland output.
#[derive(Default)]
struct OutputCursorState {
    cursor_buffer: Sp<dyn IBuffer>,
    cursor_surface: Sp<wayland::CcWlSurface>,
    cursor_wl_buffer: Sp<wayland::CcWlBuffer>,
    serial: u32,
    hotspot: Vector2D,
}

/// The wayland state of the wayland output.
#[derive(Default)]
struct OutputWaylandState {
    surface: Sp<wayland::CcWlSurface>,
    xdg_surface: Sp<xdg_shell::CcXdgSurface>,
    xdg_toplevel: Sp<xdg_shell::CcXdgToplevel>,
    frame_callback: Sp<wayland::CcWlCallback>,
    surface_size: Vector2D,
    pending_size: Vector2D,
    announced: bool,
}

/// The `wl_buffer` of each swapchain buffer (the output's `backend_state`).
type BufferCache = Vec<(Wp<dyn IBuffer>, Sp<WaylandBuffer>)>;

/// `WaylandOutput`: one window on the host.
pub struct WaylandOutput {
    pub self_: Mut<Wp<WaylandOutput>>,
    pub(crate) base: OutputBase,

    backend: Wp<WaylandBackend>,

    // frame loop — unified scheduler shared with DRM. See FrameScheduler.
    sched: FrameScheduler,
    frame_ready_listener: ListenerHandle,
    reschedule_listener: ListenerHandle,
    frame_idle: Sp<IdleFn>,

    backend_state: Mut<BufferCache>,

    cursor_state: Mut<OutputCursorState>,

    wayland_state: Mut<OutputWaylandState>,
}

impl WaylandOutput {
    /// Creates the wayland output.
    fn new(this: &Wp<WaylandOutput>, name: &str, backend: Wp<WaylandBackend>) -> WaylandOutput {
        let mut s = WaylandOutput {
            self_: Mut::new(Wp::default()),
            base: OutputBase::default(),
            backend,
            sched: FrameScheduler::default(),
            frame_ready_listener: ListenerHandle::default(),
            reschedule_listener: ListenerHandle::default(),
            frame_idle: Sp::default(),
            backend_state: Mut::new(Vec::new()),
            cursor_state: Mut::new(OutputCursorState::default()),
            wayland_state: Mut::new(OutputWaylandState::default()),
        };

        s.base.name.set(name.to_string());

        // The scheduler's frameReady signal drives the public events.frame on this output.
        let t = this.clone();
        s.frame_ready_listener = s.sched.frame_ready.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.base.events.frame.emit(());
            }
        });

        // a scheduleFrame mid frame, reschedule one more.
        let t = this.clone();
        s.reschedule_listener = s.sched.reschedule_needed.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.schedule_frame(ScheduleFrameReason::NeedsFrame);
            }
        });

        // Idle that emits the scheduled frame, fired via the core backend's idle queue
        // (addIdleEvent), which the consumer's event loop pumps every iteration. Deliberately
        // not the backend-local idleCallbacks vector: that only drains inside dispatchEvents,
        // i.e. when the wayland fd is readable, so a frame scheduled with no host traffic
        // pending (e.g. right after a focus change) would never fire.
        let t = this.clone();
        s.frame_idle = make_idle_fn(move || {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.sched.set_frame_scheduled(false);
            if this.sched.frame_in_flight() || this.sched.frame_running() {
                return;
            }
            this.sched.frame_ready.emit(());
        });

        let b = s.backend.pin();
        let log = |level: BackendLogLevel, msg: &str| b.backend.pin().log(level, msg);
        let (compositor, xdg) = {
            let state = b.wayland_state.borrow(); // leaf
            (state.compositor.clone(), state.xdg.clone())
        };

        let surface = match compositor.send_create_surface() {
            Some(proxy) => wayland::CcWlSurface::new(proxy),
            None => {
                // the connection's error stands in for `errno`.
                log(
                    BackendLogLevel::Error,
                    &format!(
                        "Output {} failed: no surface given. Errno: {}",
                        name,
                        b.connection_errno()
                    ),
                );
                drop(b);
                return s;
            }
        };
        s.wayland_state.get_mut().surface = surface.clone();

        let xdg_surface = match xdg.send_get_xdg_surface(&surface) {
            Some(proxy) => xdg_shell::CcXdgSurface::new(proxy),
            None => {
                log(
                    BackendLogLevel::Error,
                    &format!(
                        "Output {} failed: no xdgSurface given. Errno: {}",
                        name,
                        b.connection_errno()
                    ),
                );
                drop(b);
                return s;
            }
        };
        s.wayland_state.get_mut().xdg_surface = xdg_surface.clone();

        let t = this.clone();
        xdg_surface.set_configure(move |r, serial| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.log(
                BackendLogLevel::Debug,
                &format!(
                    "Output {}: configure surface with {}",
                    this.base.name.get(),
                    serial
                ),
            );
            r.send_ack_configure(serial);

            // Retain the acknowledged size for consumers that attach their listeners later.
            if this.base.modes.is_empty() {
                this.base.modes.push(make_shared(OutputMode {
                    refresh_rate: 60000,
                    preferred: true,
                    ..OutputMode::default()
                }));
            }
            let pending_size = this.wayland_state.borrow().pending_size;
            this.set_front_mode_size(pending_size);
            this.apply_configure();
        });

        let xdg_toplevel = match xdg_surface.send_get_toplevel() {
            Some(proxy) => xdg_shell::CcXdgToplevel::new(proxy),
            None => {
                log(
                    BackendLogLevel::Error,
                    &format!(
                        "Output {} failed: no xdgToplevel given. Errno: {}",
                        name,
                        b.connection_errno()
                    ),
                );
                drop(b);
                return s;
            }
        };
        s.wayland_state.get_mut().xdg_toplevel = xdg_toplevel.clone();

        let t = this.clone();
        xdg_toplevel.set_wm_capabilities(move |_r, _arr| {
            if let Some(this) = t.try_pin() {
                this.log(
                    BackendLogLevel::Debug,
                    &format!("Output {}: wm_capabilities received", this.base.name.get()),
                );
            }
        });

        let t = this.clone();
        xdg_toplevel.set_configure(move |_r, mut w, mut h, _arr| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let name = this.base.name.get();
            this.log(
                BackendLogLevel::Debug,
                &format!("Output {}: configure toplevel with {}x{}", name, w, h),
            );
            if w == 0 || h == 0 {
                this.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "Output {}: w/h is 0, sending default hardcoded 1280x720",
                        name
                    ),
                );
                w = 1280;
                h = 720;
            }
            // The following xdg_surface.configure completes and acknowledges this size.
            this.wayland_state.borrow_mut().pending_size = Vector2D::new(w as f64, h as f64);
        });

        let t = this.clone();
        xdg_toplevel.set_close(move |_r| {
            if let Some(this) = t.try_pin() {
                this.destroy();
            }
        });

        xdg_toplevel.send_set_title(&format!("HyperWM - {}", name));
        xdg_toplevel.send_set_app_id("hyperwm");

        if let Some(proxy) = compositor.send_create_region() {
            let input_region = wayland::CcWlRegion::new(proxy);
            input_region.send_add(0, 0, i32::MAX, i32::MAX);

            surface.send_set_input_region(Some(&input_region));
            surface.send_attach(None, 0, 0);
            surface.send_commit();

            input_region.send_destroy();
        }

        log(
            BackendLogLevel::Debug,
            &format!("Output {}: initialized", name),
        );

        drop(b);
        s
    }

    fn log(&self, level: BackendLogLevel, msg: &str) {
        if let Some(b) = self.backend.try_pin()
            && let Some(core) = b.backend.try_pin()
        {
            core.log(level, msg);
        }
    }

    /// `modes.front()->pixelSize = size`.
    // `OutputMode` cannot be changed behind its `Sp`, so the front mode is replaced by a copy with the new size, and a pending state that names the old mode is pointed at the new one, so that the next commit uses the new size, as an in-place update would.
    fn set_front_mode_size(&self, size: Vector2D) {
        let old = self.base.modes.at(0);
        if old.pixel_size == size {
            return;
        }
        let new = make_shared(OutputMode {
            pixel_size: size,
            ..(*old).clone()
        });
        self.base.modes.with_mut(|modes| modes[0] = new.clone());
        if self.base.state.state().mode == old {
            self.base.state.set_mode(new);
        }
    }

    fn apply_configure(&self) {
        let Some(backend) = self.backend.try_pin() else {
            return;
        };
        if !backend.backend.pin().ready.get()
            || !self.base.swapchain.valid()
            || self.base.modes.is_empty()
        {
            return;
        }

        // Signal handlers may destroy the output. Keep it alive and stop notifying it
        // if it is removed from the backend during an announcement or state change.
        let output = self.self_.lock();
        let active = || backend.outputs.any(|o| *o == output);
        if !active() {
            return;
        }

        if !self.wayland_state.borrow().announced {
            self.wayland_state.borrow_mut().announced = true;
            backend
                .backend
                .pin()
                .events
                .new_output
                .emit(upcast!(output.clone(), dyn IOutput));
            if !active() {
                return;
            }
        }

        let size = self.base.modes.at(0).pixel_size;
        self.base.events.state.emit(StateEvent { size });
        if !active() {
            return;
        }

        self.base.needs_frame.set(true);
        self.sched.frame_ready.emit(());
    }

    fn wl_buffer_from_buffer(&self, buffer: Sp<dyn IBuffer>) -> Sp<WaylandBuffer> {
        // the predicate calls into the swapchain, so the stale entries are found first and erased by identity.
        let swapchain = self.base.swapchain.get();
        let stale: Vec<Sp<WaylandBuffer>> = self
            .backend_state
            .snapshot()
            .into_iter()
            .filter(|(k, _)| k.expired() || !swapchain.contains(k.lock()))
            .map(|(_, v)| v)
            .collect();
        self.backend_state
            .erase_if(|(_, v)| stale.iter().any(|s| s == v));
        drop(stale);

        if let Some((_, v)) = self.backend_state.find(|(k, _)| *k == buffer) {
            return v;
        }

        // create a new one
        let backend = self.backend.clone();
        let wl_buffer =
            make_shared_cyclic(|this| WaylandBuffer::new(this, buffer.clone(), backend));

        if !wl_buffer.good() {
            return Sp::null();
        }

        self.backend_state
            .push((buffer.downgrade(), wl_buffer.clone()));

        wl_buffer
    }

    fn on_frame_done(&self) {
        // Mirrors DRM's handlePF: settle scheduler state, emit present, then emit frame
        // via the scheduler signal. The loop self-limits — if the consumer doesn't
        // commit (its needsFrame bit clears in renderMonitor), no new wl_surface.frame
        // is registered (registration lives in commit()), so no further done arrives.
        let old = std::mem::take(&mut self.wayland_state.borrow_mut().frame_callback);
        drop(old);
        self.sched.on_frame_complete();

        let _frame_running = FrameRunningGuard::new(&self.sched);

        self.base.events.present.emit(PresentEvent {
            presented: true,
            ..PresentEvent::default()
        });

        self.sched.frame_ready.emit(());
    }

    fn on_enter(&self, pointer: &Sp<wayland::CcWlPointer>, serial: u32) {
        self.cursor_state.borrow_mut().serial = serial;

        let (cursor_surface, hotspot) = {
            let cursor = self.cursor_state.borrow(); // leaf
            (cursor.cursor_surface.clone(), cursor.hotspot)
        };
        if !cursor_surface.valid() {
            return;
        }

        pointer.send_set_cursor(
            serial,
            Some(&cursor_surface),
            hotspot.x as i32,
            hotspot.y as i32,
        );
    }

    /// The size of the last committed buffer (`wayland_state.surface_size`).
    pub fn surface_size(&self) -> Vector2D {
        self.wayland_state.borrow().surface_size
    }

    /// The host's `wl_surface` of this window, when it exists.
    pub fn surface_proxy(&self) -> Option<Proxy> {
        let surface = self.wayland_state.borrow().surface.clone();
        if surface.valid() {
            surface.resource()
        } else {
            None
        }
    }
}

impl Object for WaylandOutput {
    /// Releases the resources of the wayland output.
    fn destructor(&self) {
        self.base.events.destroy.emit(());
        // frameIdle captures a raw this and may still be queued; pull it before we die.
        // the monitor list can hold the output past its backend; a backend that is gone has no idle queue to clean.
        if let Some(backend) = self.backend.try_pin()
            && let Some(core) = backend.backend.try_pin()
        {
            core.remove_idle_event(self.frame_idle.clone());
        }
        let (toplevel, xdg_surface, surface) = {
            let state = self.wayland_state.borrow(); // leaf
            (
                state.xdg_toplevel.clone(),
                state.xdg_surface.clone(),
                state.surface.clone(),
            )
        };
        if toplevel.valid() {
            toplevel.send_destroy();
        }
        if xdg_surface.valid() {
            xdg_surface.send_destroy();
        }
        if surface.valid() {
            surface.send_destroy();
        }
        // the IOutput destructor
        output_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(WaylandOutput: dyn IOutput);

impl IOutput for WaylandOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        let snapshot = self.base.state.snapshot();
        let state = snapshot.state();
        let name = self.base.name.get();
        let mode = state.mode.lock();
        let pixel_size = if state.custom_mode.valid() {
            state.custom_mode.pixel_size
        } else if mode.valid() {
            mode.pixel_size
        } else {
            self.log(
                BackendLogLevel::Error,
                &format!("Output {}: pending state rejected: invalid mode", name),
            );
            return false;
        };

        let format = state.drm_format;

        if format == DRM_FORMAT_INVALID {
            self.log(
                BackendLogLevel::Error,
                &format!("Output {}: pending state rejected: invalid format", name),
            );
            return false;
        }

        let swapchain = self.base.swapchain.get();
        if !swapchain.valid() {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Output {}: no swapchain, lying because it will soon be here",
                    name
                ),
            );
            return true;
        }

        if !swapchain.reconfigure(&SwapchainOptions {
            length: swapchain.current_options().length,
            size: pixel_size,
            format,
            ..SwapchainOptions::default()
        }) {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Output {}: pending state rejected: swapchain failed reconfiguring",
                    name
                ),
            );
            return false;
        }

        if !state.buffer.valid() {
            // if the consumer explicitly committed a null buffer, that's a violation.
            if state.committed & OUTPUT_STATE_BUFFER != 0 {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Output {}: pending state rejected: no buffer", name),
                );
                return false;
            }

            self.base.events.commit.emit(());
            self.base.state.consume(&snapshot);
            return true;
        }

        let wl_buffer = self.wl_buffer_from_buffer(state.buffer.clone());

        if !wl_buffer.valid() {
            self.log(
                BackendLogLevel::Error,
                &format!("Output {}: pending state rejected: no wlBuffer??", name),
            );
            return false;
        }

        if wl_buffer.pending_release.get() {
            self.log(
                BackendLogLevel::Warning,
                &format!("Output {}: pending state has a non-released buffer??", name),
            );
        }

        wl_buffer.pending_release.set(true);

        let surface = self.wayland_state.borrow().surface.clone();
        surface.send_attach(Some(&wl_buffer.wayland_state.buffer), 0, 0);
        surface.send_damage_buffer(0, 0, i32::MAX, i32::MAX);

        // Register the next wl_surface.frame callback as part of this commit's pending state,
        // but only if one isn't already pending. A consumer that commits twice in quick
        // succession (e.g. cursor + buffer) shares the in-flight callback — when it fires,
        // onFrameDone runs and the next render cycle registers a fresh one. Mirrors DRM's
        // "one flip in flight per CRTC" invariant, expressed via the scheduler.
        //
        // PROTOCOL: wl_surface.frame becomes part of pending state and takes effect on the
        // NEXT wl_surface.commit. So the frame request must precede sendCommit() — sending
        // it after commit would queue the callback for a future commit that never happens.
        if !self.sched.frame_in_flight() {
            // without a callback (dead connection) no frame is marked in flight.
            if let Some(proxy) = surface.send_frame() {
                let callback = wayland::CcWlCallback::new(proxy);
                let this = self.self_.get();
                callback.set_done(move |_r, _ms| {
                    if let Some(this) = this.try_pin() {
                        this.on_frame_done();
                    }
                });
                self.wayland_state.borrow_mut().frame_callback = callback;
                self.sched.on_frame_submitted();
            }
        }

        surface.send_commit();
        self.wayland_state.borrow_mut().surface_size = state.buffer.buffer_base().size.get();

        // Flush immediately: commit() runs from the consumer's render path, outside
        // dispatchEvents() (which flushes only at its top). Without this the buffer commit and
        // frame request sit unflushed, the host never sends wl_callback.done, the fd never
        // becomes readable, and the frame loop deadlocks.
        if let Some(backend) = self.backend.try_pin() {
            backend.flush();
        }

        self.base.events.commit.emit(());
        self.base.state.consume(&snapshot);
        self.base.needs_frame.set(false);

        true
    }

    fn test(&self) -> bool {
        true // TODO:
    }

    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        upcast!(self.backend.lock(), dyn IBackendImplementation)
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        // TODO
        // this is technically wrong because this returns the format table formats
        // the actually supported formats are given by tranche formats
        // the backend's list already prefers the main device's tranches (see the header).
        self.backend.pin().get_render_formats()
    }

    fn set_cursor(&self, buffer: Sp<dyn IBuffer>, hotspot: &Vector2D) -> bool {
        let backend = self.backend.pin();
        let name = self.base.name.get();
        let (compositor, shm, dmabuf) = {
            let state = backend.wayland_state.borrow(); // leaf
            (
                state.compositor.clone(),
                state.shm.clone(),
                state.dmabuf.clone(),
            )
        };

        if !self.cursor_state.borrow().cursor_surface.valid() {
            if let Some(proxy) = compositor.send_create_surface() {
                self.cursor_state.borrow_mut().cursor_surface = wayland::CcWlSurface::new(proxy);
            }
        }

        let cursor_surface = self.cursor_state.borrow().cursor_surface.clone();
        if !cursor_surface.valid() {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Output {}: Failed to create a wl_surface for the cursor",
                    name
                ),
            );
            return false;
        }

        if !buffer.valid() {
            let (old_buffer, old_wl_buffer) = {
                let mut cursor = self.cursor_state.borrow_mut(); // leaf
                (
                    std::mem::take(&mut cursor.cursor_buffer),
                    std::mem::take(&mut cursor.cursor_wl_buffer),
                )
            };
            drop(old_buffer);
            drop(old_wl_buffer);
            let (serial, hotspot) = {
                let cursor = self.cursor_state.borrow(); // leaf
                (cursor.serial, cursor.hotspot)
            };
            if let Some(pointer) = backend.pointers.snapshot().first() {
                pointer
                    .pointer
                    .send_set_cursor(serial, None, hotspot.x as i32, hotspot.y as i32);
            }
            return true;
        }

        {
            let mut cursor = self.cursor_state.borrow_mut(); // leaf
            cursor.cursor_buffer = buffer.clone();
            cursor.hotspot = *hotspot;
        }

        let cursor_wl_buffer: Sp<wayland::CcWlBuffer>;
        if buffer.shm().success {
            let attrs = buffer.shm();
            let (pixel_data, _fmt, buf_len) = buffer.begin_data_ptr(0);

            let Some(fd) = allocate_shm_file(buf_len) else {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Output {}: Failed to allocate a shm file", name),
                );
                return false;
            };

            if pixel_data.is_null() && buf_len > 0 {
                // copying from a null mapping is reported as a failed copy.
                self.log(
                    BackendLogLevel::Error,
                    &format!("Output {}: Failed to mmap the cursor pixel data", name),
                );
                return false;
            }
            // SAFETY: `begin_data_ptr` hands out `buf_len` readable bytes that stay valid until `end_data_ptr`, which nothing calls here.
            let pixels: &[u8] = if buf_len == 0 {
                &[]
            } else {
                unsafe { std::slice::from_raw_parts(pixel_data, buf_len) }
            };
            if write_all_at(&fd, pixels).is_err() {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Output {}: Failed to mmap the cursor pixel data", name),
                );
                return false;
            }

            let Some(pool) = shm
                .send_create_pool(fd.as_fd(), buf_len as i32)
                .map(wayland::CcWlShmPool::new)
            else {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Output {}: Failed to submit a wl_shm pool", name),
                );
                return false;
            };

            cursor_wl_buffer = pool
                .send_create_buffer(
                    0,
                    attrs.size.x as i32,
                    attrs.size.y as i32,
                    attrs.stride,
                    shm_format_from_drm(attrs.format),
                )
                .map(wayland::CcWlBuffer::new)
                .unwrap_or_default();

            drop(pool);

            drop(fd);
        } else {
            let attrs = buffer.dmabuf();
            if attrs.success {
                let Some(params) = dmabuf
                    .send_create_params()
                    .map(linux_dmabuf_v1::CcZwpLinuxBufferParamsV1::new)
                else {
                    self.log(
                        BackendLogLevel::Error,
                        &format!("Output {}: Failed to create a buffer for cursor", name),
                    );
                    return false;
                };

                for i in 0..attrs.planes.clamp(0, 4) as usize {
                    let (hi, lo) = modifier_halves(attrs.modifier);
                    if let Some(fd) = borrow_fd(attrs.fds[i]) {
                        params.send_add(fd, i as u32, attrs.offsets[i], attrs.strides[i], hi, lo);
                    }
                }

                cursor_wl_buffer = params
                    .send_create_immed(
                        attrs.size.x as i32,
                        attrs.size.y as i32,
                        attrs.format,
                        linux_dmabuf_v1::ZwpLinuxBufferParamsV1Flags(0),
                    )
                    .map(wayland::CcWlBuffer::new)
                    .unwrap_or_default();
            } else {
                self.log(
                    BackendLogLevel::Error,
                    &format!(
                        "Output {}: Failed to create a buffer for cursor: No known attrs (tried dmabuf / shm)",
                        name
                    ),
                );
                return false;
            }
        }

        self.cursor_state.borrow_mut().cursor_wl_buffer = cursor_wl_buffer.clone();

        if !cursor_wl_buffer.valid() {
            self.log(
                BackendLogLevel::Error,
                &format!("Output {}: Failed to create a buffer for cursor", name),
            );
            return false;
        }

        cursor_surface.send_set_buffer_scale(1);
        cursor_surface.send_set_buffer_transform(wayland::WlOutputTransform::NORMAL);
        cursor_surface.send_attach(Some(&cursor_wl_buffer), 0, 0);
        cursor_surface.send_damage(0, 0, i32::MAX, i32::MAX);
        cursor_surface.send_commit();

        // this may fail if we are not in focus
        let (serial, hotspot) = {
            let cursor = self.cursor_state.borrow(); // leaf
            (cursor.serial, cursor.hotspot)
        };
        if let Some(pointer) = backend.pointers.snapshot().first()
            && serial != 0
        {
            pointer.pointer.send_set_cursor(
                serial,
                Some(&cursor_surface),
                hotspot.x as i32,
                hotspot.y as i32,
            );
        }

        true
    }

    fn move_cursor(&self, _coord: &Vector2D, _skip_schedule: bool) {}

    fn cursor_plane_size(&self) -> Vector2D {
        Vector2D::new(-1.0, -1.0) // no limit
    }

    fn schedule_frame(&self, reason: ScheduleFrameReason) {
        backend_trace!(self.log(
            BackendLogLevel::Trace,
            &format!(
                "WaylandOutput::schedule_frame: reason {}, needsFrame {}, canSchedule {}",
                reason as u32,
                self.base.needs_frame.get(),
                self.sched.can_schedule()
            ),
        ););
        let _ = reason;
        self.base.needs_frame.set(true);

        // scheduled from inside a running frame, schedule it once the running frame is done.
        if self.sched.frame_running() {
            self.sched.request_reschedule();
            return;
        }

        if !self.sched.can_schedule() {
            return;
        }

        self.sched.set_frame_scheduled(true);
        self.backend
            .pin()
            .backend
            .pin()
            .add_idle_event(self.frame_idle.clone());
    }

    fn destroy(&self) -> bool {
        let backend = self.backend.pin();
        let this = self.self_.lock();
        if backend.focused_output.get() == this {
            backend.focused_output.reset();
        }

        self.base.events.destroy.emit(());
        let surface = self.wayland_state.borrow().surface.clone();
        if surface.valid() {
            surface.send_attach(None, 0, 0);
            surface.send_commit();
        }
        let old = std::mem::take(&mut self.wayland_state.borrow_mut().frame_callback);
        drop(old);
        self.sched.invalidate();
        backend.outputs.erase_if(|o| *o == this);
        true
    }

    fn pending_page_flip(&self) -> bool {
        self.sched.frame_in_flight()
    }

    fn pending_idle_frame(&self) -> bool {
        self.sched.frame_scheduled()
    }
}

/// Writes all of `data` at the start of `fd`.
fn write_all_at(fd: &OwnedFd, mut data: &[u8]) -> io::Result<()> {
    let mut offset = 0u64;
    while !data.is_empty() {
        match rustix::io::pwrite(fd, data, offset) {
            Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero)),
            Ok(n) => {
                data = &data[n..];
                offset += n as u64;
            }
            Err(rustix::io::Errno::INTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- keyboard

/// The wayland keyboard.
pub struct WaylandKeyboard {
    base: KeyboardBase,
    pub keyboard: Sp<wayland::CcWlKeyboard>,
    pub backend: Wp<WaylandBackend>,

    name: String,
}

impl WaylandKeyboard {
    /// Creates the wayland keyboard.
    fn new(
        this: &Wp<WaylandKeyboard>,
        keyboard: Sp<wayland::CcWlKeyboard>,
        backend: Wp<WaylandBackend>,
    ) -> WaylandKeyboard {
        let s = WaylandKeyboard {
            base: KeyboardBase::default(),
            keyboard,
            backend,
            name: "wl_keyboard".to_string(),
        };

        if !s.keyboard.valid() || s.keyboard.resource().is_none() {
            return s;
        }

        s.backend
            .pin()
            .backend
            .pin()
            .log(BackendLogLevel::Debug, "New wayland keyboard wl_keyboard");

        let t = this.clone();
        s.keyboard.set_key(move |_r, _serial, time_ms, key, state| {
            if let Some(this) = t.try_pin() {
                this.base.events.key.emit(KeyboardKeyEvent {
                    time_ms,
                    key,
                    pressed: state == wayland::WlKeyboardKeyState::PRESSED,
                });
            }
        });

        let t = this.clone();
        s.keyboard
            .set_modifiers(move |_r, _serial, depressed, latched, locked, group| {
                if let Some(this) = t.try_pin() {
                    this.base.events.modifiers.emit(KeyboardModifiersEvent {
                        depressed,
                        latched,
                        locked,
                        group,
                    });
                }
            });

        s
    }
}

impl Object for WaylandKeyboard {
    /// `WaylandKeyboard::destructor`, then `the IKeyboard destructor`.
    fn destructor(&self) {
        keyboard_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(WaylandKeyboard: dyn IKeyboard);

impl IKeyboard for WaylandKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.base
    }

    fn get_name(&self) -> String {
        self.name.clone()
    }
}

// ---------------------------------------------------------------- pointer

/// The wayland pointer.
pub struct WaylandPointer {
    base: PointerBase,
    pub pointer: Sp<wayland::CcWlPointer>,
    pub backend: Wp<WaylandBackend>,

    name: String,
}

impl WaylandPointer {
    /// Creates the wayland pointer.
    fn new(
        this: &Wp<WaylandPointer>,
        pointer: Sp<wayland::CcWlPointer>,
        backend: Wp<WaylandBackend>,
    ) -> WaylandPointer {
        let s = WaylandPointer {
            base: PointerBase::default(),
            pointer,
            backend,
            name: "wl_pointer".to_string(),
        };

        if !s.pointer.valid() || s.pointer.resource().is_none() {
            return s;
        }

        s.backend
            .pin()
            .backend
            .pin()
            .log(BackendLogLevel::Debug, "New wayland pointer wl_pointer");

        let t = this.clone();
        s.pointer.set_motion(move |_r, time_ms, x, y| {
            if let Some(this) = t.try_pin() {
                this.emit_warp(time_ms, x, y);
            }
        });

        let t = this.clone();
        s.pointer.set_enter(move |_r, serial, surface, x, y| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let backend = this.backend.pin();
            backend.last_enter_serial.set(serial);

            for o in backend.outputs.snapshot() {
                let output_surface = o.surface_proxy();
                if output_surface.is_none() || output_surface.as_ref() != surface {
                    continue;
                }

                backend.focused_output.set(o.downgrade());
                backend.backend.pin().log(
                    BackendLogLevel::Debug,
                    &format!("[wayland] focus changed: {}", o.base.name.get()),
                );
                o.on_enter(&this.pointer, serial);
                this.emit_warp(steady_ms(), x, y);
                break;
            }
        });

        let t = this.clone();
        s.pointer.set_leave(move |_r, _serial, surface| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let backend = this.backend.pin();
            for o in backend.outputs.snapshot() {
                let output_surface = o.surface_proxy();
                if output_surface.is_none() || output_surface.as_ref() != surface {
                    continue;
                }

                o.cursor_state.borrow_mut().serial = 0;
                if backend.focused_output.lock() == o {
                    backend.focused_output.reset();
                }
                break;
            }
        });

        let t = this.clone();
        s.pointer
            .set_button(move |_r, _serial, time_ms, button, state| {
                if let Some(this) = t.try_pin() {
                    this.base.events.button.emit(PointerButtonEvent {
                        time_ms,
                        button,
                        pressed: state == wayland::WlPointerButtonState::PRESSED,
                    });
                }
            });

        let t = this.clone();
        s.pointer.set_axis(move |_r, time_ms, axis, value| {
            if let Some(this) = t.try_pin() {
                this.base.events.axis.emit(PointerAxisEvent {
                    time_ms,
                    axis: if axis == wayland::WlPointerAxis::HORIZONTAL_SCROLL {
                        PointerAxis::Horizontal
                    } else {
                        PointerAxis::Vertical
                    },
                    delta: value.to_f64(),
                    ..PointerAxisEvent::default()
                });
            }
        });

        let t = this.clone();
        s.pointer.set_frame(move |_r| {
            if let Some(this) = t.try_pin() {
                this.base.events.frame.emit(());
            }
        });

        s
    }

    fn emit_warp(&self, time_ms: u32, x: Fixed, y: Fixed) {
        let output = self.backend.pin().focused_output.lock();
        if !output.valid() {
            return;
        }
        let surface_size = output.surface_size();
        if surface_size.x <= 0.0 || surface_size.y <= 0.0 {
            return;
        }

        self.base.events.warp.emit(PointerWarpEvent {
            time_ms,
            absolute: Vector2D::new(x.to_f64(), y.to_f64()) / surface_size,
            output: upcast!(output.downgrade(), dyn IOutput),
        });
    }
}

impl Object for WaylandPointer {
    /// `WaylandPointer::destructor`, then `the IPointer destructor`.
    fn destructor(&self) {
        pointer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(WaylandPointer: dyn IPointer);

impl IPointer for WaylandPointer {
    fn pointer_base(&self) -> &PointerBase {
        &self.base
    }

    fn get_name(&self) -> String {
        self.name.clone()
    }
}

// ---------------------------------------------------------------- backend

/// The wayland state of the wayland backend.
#[derive(Default)]
struct BackendWaylandState {
    display: Option<Connection>,

    // hw-s types
    registry: Sp<wayland::CcWlRegistry>,
    seat: Sp<wayland::CcWlSeat>,
    shm: Sp<wayland::CcWlShm>,
    xdg: Sp<xdg_shell::CcXdgWmBase>,
    compositor: Sp<wayland::CcWlCompositor>,
    dmabuf: Sp<linux_dmabuf_v1::CcZwpLinuxDmabufV1>,
    dmabuf_feedback: Sp<linux_dmabuf_v1::CcZwpLinuxDmabufFeedbackV1>,

    // control
    dmabuf_failed: bool,
}

/// The drm state of the wayland backend.
#[derive(Default)]
struct BackendDrmState {
    fd: Option<OwnedFd>,
    node_name: String,
}

/// HyperWM: one tranche of the default dmabuf feedback while it is sent.
#[derive(Clone, Default)]
struct DmabufTranche {
    target_device: Option<u64>,
    indices: Vec<u16>,
}

/// HyperWM: the parts of the default dmabuf feedback the table-based path ignores (the
/// main device's number, the table and the tranches).
#[derive(Default)]
struct DmabufFeedbackState {
    main_device: Option<u64>,
    table: Vec<(u32, u64)>,
    pending: DmabufTranche,
    tranches: Vec<DmabufTranche>,
    /// The formats of the tranches on the main device, as of the last `done`.
    main_device_formats: Vec<DrmFormat>,
}

/// The wayland backend.
pub struct WaylandBackend {
    pub self_: Mut<Wp<WaylandBackend>>,

    pub(crate) backend: Wp<Backend>,
    pub(crate) outputs: Mut<Vec<Sp<WaylandOutput>>>,
    keyboards: Mut<Vec<Sp<WaylandKeyboard>>>,
    pointers: Mut<Vec<Sp<WaylandPointer>>>,
    idle_callbacks: Mut<Vec<Rc<dyn Fn()>>>,

    // pointer focus
    focused_output: Mut<Wp<WaylandOutput>>,
    last_enter_serial: Mut<u32>,

    // state
    last_output_id: Mut<usize>,

    // dmabuf formats
    dmabuf_formats: Mut<Vec<DrmFormat>>,

    wayland_state: Mut<BackendWaylandState>,

    drm_state: Mut<BackendDrmState>,

    /// HyperWM: the feedback's tranches (see the header).
    feedback: Mut<DmabufFeedbackState>,
    /// HyperWM: the host connection failed; nothing is dispatched any more.
    disconnected: Mut<bool>,
}

impl WaylandBackend {
    /// Creates the wayland backend.
    pub fn new(backend: Sp<Backend>) -> WaylandBackend {
        WaylandBackend {
            self_: Mut::new(Wp::default()),
            backend: backend.downgrade(),
            outputs: Mut::new(Vec::new()),
            keyboards: Mut::new(Vec::new()),
            pointers: Mut::new(Vec::new()),
            idle_callbacks: Mut::new(Vec::new()),
            focused_output: Mut::new(Wp::default()),
            last_enter_serial: Mut::new(0),
            last_output_id: Mut::new(0),
            dmabuf_formats: Mut::new(Vec::new()),
            wayland_state: Mut::new(BackendWaylandState::default()),
            drm_state: Mut::new(BackendDrmState::default()),
            feedback: Mut::new(DmabufFeedbackState::default()),
            disconnected: Mut::new(false),
        }
    }

    fn log(&self, level: BackendLogLevel, msg: &str) {
        if let Some(backend) = self.backend.try_pin() {
            backend.log(level, msg);
        }
    }

    fn connection(&self) -> Option<Connection> {
        self.wayland_state.borrow().display.clone()
    }

    /// `wl_display_flush`. Errors stay in the connection and are handled at
    /// the next dispatch.
    fn flush(&self) {
        if let Some(display) = self.connection() {
            let _ = display.flush();
        }
    }

    /// The errno of the connection's error, `0` when there is none.
    fn connection_errno(&self) -> i32 {
        self.connection()
            .and_then(|c| c.get_error())
            .and_then(|e| e.raw_os_error())
            .unwrap_or(0)
    }

    /// The outputs (windows) of this backend.
    pub fn outputs(&self) -> Vec<Sp<WaylandOutput>> {
        self.outputs.snapshot()
    }

    /// The serial of the last `wl_pointer.enter`.
    pub fn last_enter_serial(&self) -> u32 {
        self.last_enter_serial.get()
    }

    /// The output that has the host's pointer focus.
    pub fn focused_output(&self) -> Wp<WaylandOutput> {
        self.focused_output.get()
    }

    /// The render node the host named, empty when it named none.
    pub fn drm_node_name(&self) -> String {
        self.drm_state.borrow().node_name.clone()
    }

    /// The whole dmabuf format table as merged by the backend (`dmabuf_formats`).
    pub fn format_table_formats(&self) -> Vec<DrmFormat> {
        self.dmabuf_formats.get()
    }

    /// Whether the connection to the host failed.
    pub fn is_disconnected(&self) -> bool {
        self.disconnected.get()
    }

    pub fn set_cursor(&self, _buffer: Sp<dyn IBuffer>, _hotspot: &Vector2D) -> bool {
        // TODO:
        true
    }

    /// Binds a global at the lower of `offered` and the backend's version.
    // A host offering less than `minimum` counts as missing the global.
    fn bind(
        &self,
        registry: &wayland::CcWlRegistry,
        id: u32,
        interface: &'static Interface,
        offered: u32,
        wanted: u32,
        minimum: u32,
    ) -> Option<Proxy> {
        let version = offered.min(wanted);
        if version < minimum {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Wayland backend: {} version {} is below the required {}",
                    interface.name, offered, minimum
                ),
            );
            return None;
        }

        backend_trace!(self.log(
            BackendLogLevel::Trace,
            &format!(
                "  > binding to global: {} (version {}) with id {}",
                interface.name, version, id
            ),
        ););

        registry.send_bind(id, interface, version)
    }

    fn on_global(&self, registry: &wayland::CcWlRegistry, id: u32, name: &str, version: u32) {
        backend_trace!(self.log(
            BackendLogLevel::Trace,
            &format!(
                " | received global: {} (version {}) with id {}",
                name, version, id
            ),
        ););

        if name == "wl_seat" {
            let Some(proxy) = self.bind(
                registry,
                id,
                &wayland::WL_SEAT_INTERFACE,
                version,
                WL_SEAT_VERSION,
                1,
            ) else {
                return;
            };
            self.wayland_state.borrow_mut().seat = wayland::CcWlSeat::new(proxy);
            self.init_seat();
        } else if name == "xdg_wm_base" {
            let Some(proxy) = self.bind(
                registry,
                id,
                &xdg_shell::XDG_WM_BASE_INTERFACE,
                version,
                XDG_WM_BASE_VERSION,
                1,
            ) else {
                return;
            };
            self.wayland_state.borrow_mut().xdg = xdg_shell::CcXdgWmBase::new(proxy);
            self.init_shell();
        } else if name == "wl_compositor" {
            let Some(proxy) = self.bind(
                registry,
                id,
                &wayland::WL_COMPOSITOR_INTERFACE,
                version,
                WL_COMPOSITOR_VERSION,
                4,
            ) else {
                return;
            };
            self.wayland_state.borrow_mut().compositor = wayland::CcWlCompositor::new(proxy);
        } else if name == "wl_shm" {
            let Some(proxy) = self.bind(
                registry,
                id,
                &wayland::WL_SHM_INTERFACE,
                version,
                WL_SHM_VERSION,
                1,
            ) else {
                return;
            };
            self.wayland_state.borrow_mut().shm = wayland::CcWlShm::new(proxy);
        } else if name == "zwp_linux_dmabuf_v1" {
            let Some(proxy) = self.bind(
                registry,
                id,
                &linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                version,
                ZWP_LINUX_DMABUF_V1_VERSION,
                4,
            ) else {
                return;
            };
            self.wayland_state.borrow_mut().dmabuf =
                linux_dmabuf_v1::CcZwpLinuxDmabufV1::new(proxy);
            if !self.init_dmabuf() {
                self.log(
                    BackendLogLevel::Error,
                    "Wayland backend cannot start: zwp_linux_dmabuf_v1 init failed",
                );
                self.wayland_state.borrow_mut().dmabuf_failed = true;
            }
        }
    }

    fn init_seat(&self) {
        let seat = self.wayland_state.borrow().seat.clone();
        let this = self.self_.get();
        seat.set_capabilities(move |r, cap| {
            let Some(this) = this.try_pin() else {
                return;
            };
            let has_keyboard = cap.0 & wayland::WlSeatCapability::KEYBOARD.0 != 0;
            let has_pointer = cap.0 & wayland::WlSeatCapability::POINTER.0 != 0;

            if has_keyboard && this.keyboards.is_empty() {
                let keyboard = r
                    .send_get_keyboard()
                    .map(wayland::CcWlKeyboard::new)
                    .unwrap_or_default();
                let backend = this.self_.get();
                let k = make_shared_cyclic(|t| WaylandKeyboard::new(t, keyboard, backend));
                this.keyboards.push(k.clone());
                let core = this.backend.clone();
                this.idle_callbacks.push(Rc::new(move || {
                    core.pin()
                        .events
                        .new_keyboard
                        .emit(upcast!(k.clone(), dyn IKeyboard));
                }));
            } else if !has_keyboard && !this.keyboards.is_empty() {
                this.keyboards.clear();
            }

            if has_pointer && this.pointers.is_empty() {
                let pointer = r
                    .send_get_pointer()
                    .map(wayland::CcWlPointer::new)
                    .unwrap_or_default();
                let backend = this.self_.get();
                let p = make_shared_cyclic(|t| WaylandPointer::new(t, pointer, backend));
                this.pointers.push(p.clone());
                let core = this.backend.clone();
                this.idle_callbacks.push(Rc::new(move || {
                    core.pin()
                        .events
                        .new_pointer
                        .emit(upcast!(p.clone(), dyn IPointer));
                }));
            } else if !has_pointer && !this.pointers.is_empty() {
                this.pointers.clear();
            }
        });
    }

    fn init_shell(&self) {
        let xdg = self.wayland_state.borrow().xdg.clone();
        xdg.set_ping(|r, serial| r.send_pong(serial));
    }

    fn init_dmabuf(&self) -> bool {
        let dmabuf = self.wayland_state.borrow().dmabuf.clone();
        let Some(feedback) = dmabuf
            .send_get_default_feedback()
            .map(linux_dmabuf_v1::CcZwpLinuxDmabufFeedbackV1::new)
        else {
            self.log(
                BackendLogLevel::Error,
                "init_dmabuf: failed to get default feedback",
            );
            return false;
        };
        self.wayland_state.borrow_mut().dmabuf_feedback = feedback.clone();

        let this = self.self_.get();
        feedback.set_done(move |_r| {
            let Some(this) = this.try_pin() else {
                return;
            };
            // no-op
            this.log(BackendLogLevel::Debug, "zwp_linux_dmabuf_v1: Got done");
            // the tranches on the main device become the render formats (see the header).
            this.on_feedback_done();
        });

        let this = self.self_.get();
        feedback.set_main_device(move |_r, device_arr| {
            let Some(this) = this.try_pin() else {
                return;
            };
            this.on_main_device(device_arr);
        });

        let this = self.self_.get();
        feedback.set_format_table(move |_r, fd, size| {
            let Some(this) = this.try_pin() else {
                return;
            };
            this.on_format_table(fd, size);
        });

        let this = self.self_.get();
        feedback.set_tranche_target_device(move |_r, device_arr| {
            if let Some(this) = this.try_pin() {
                this.feedback.borrow_mut().pending.target_device = dev_from_array(device_arr);
            }
        });

        let this = self.self_.get();
        feedback.set_tranche_formats(move |_r, indices| {
            if let Some(this) = this.try_pin() {
                let indices: Vec<u16> = indices
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|i| u16::from_ne_bytes(*i))
                    .collect();
                this.feedback.borrow_mut().pending.indices.extend(indices);
            }
        });

        let this = self.self_.get();
        feedback.set_tranche_done(move |_r| {
            if let Some(this) = this.try_pin() {
                let mut feedback = this.feedback.borrow_mut(); // leaf
                let tranche = std::mem::take(&mut feedback.pending);
                feedback.tranches.push(tranche);
            }
        });

        if let Some(display) = self.connection() {
            let _ = display.roundtrip();
        }

        let node_name = self.drm_state.borrow().node_name.clone();
        if !node_name.is_empty() {
            let open_node = self.backend.pin().session_environment().open_node;
            let flags = (rustix::fs::OFlags::RDWR
                | rustix::fs::OFlags::NONBLOCK
                | rustix::fs::OFlags::CLOEXEC)
                .bits() as i32;
            let fd = match open_node(Path::new(&node_name), flags) {
                Ok(fd) => fd,
                Err(_) => {
                    self.log(
                        BackendLogLevel::Error,
                        &format!("zwp_linux_dmabuf_v1: Failed to open node {}", node_name),
                    );
                    return false;
                }
            };
            let raw = fd.as_raw_fd();
            self.drm_state.borrow_mut().fd = Some(fd);

            self.log(
                BackendLogLevel::Debug,
                &format!(
                    "zwp_linux_dmabuf_v1: opened node {} with fd {}",
                    node_name, raw
                ),
            );
        }

        true
    }

    /// The `main_device` handler of `init_dmabuf`.
    fn on_main_device(&self, device_arr: &[u8]) {
        self.log(
            BackendLogLevel::Debug,
            "zwp_linux_dmabuf_v1: Got main device",
        );

        // a wrong array size is logged and ignored.
        let Some(device) = dev_from_array(device_arr) else {
            self.log(
                BackendLogLevel::Error,
                "zwp_linux_dmabuf_v1: main device array has the wrong size",
            );
            return;
        };
        self.feedback.borrow_mut().main_device = Some(device);

        let roots = self.backend.pin().session_environment().drm_roots;
        let drm_dev = match drm_get_device_from_dev_id_in(&roots, device, 0) {
            Ok(dev) => dev,
            Err(_) => {
                self.log(
                    BackendLogLevel::Error,
                    "zwp_linux_dmabuf_v1: drmGetDeviceFromDevId failed",
                );
                return;
            }
        };

        let name: Option<String>;
        if drm_dev.available_nodes & (1 << DRM_NODE_RENDER) != 0 {
            name = drm_dev.nodes[DRM_NODE_RENDER].clone();
        } else {
            // Likely a split display/render setup. Pick the primary node and hope
            // Mesa will open the right render node under-the-hood.
            // without a primary node the name stays empty and is reported below.
            name = if drm_dev.available_nodes & (1 << DRM_NODE_PRIMARY) != 0 {
                drm_dev.nodes[DRM_NODE_PRIMARY].clone()
            } else {
                None
            };
            self.log(
                BackendLogLevel::Warning,
                "zwp_linux_dmabuf_v1: DRM device has no render node, using primary.",
            );
        }

        let Some(name) = name else {
            self.log(BackendLogLevel::Error, "zwp_linux_dmabuf_v1: no node name");
            return;
        };

        self.drm_state.borrow_mut().node_name = name.clone();

        self.log(
            BackendLogLevel::Debug,
            &format!("zwp_linux_dmabuf_v1: Got node {}", name),
        );
    }

    /// The `format_table` handler of `init_dmabuf`.
    fn on_format_table(&self, fd: OwnedFd, size: u32) {
        let size = size as usize;
        // SAFETY: a private read-only mapping of the host's table; it is only read below and unmapped before the fd closes.
        let format_table = unsafe {
            rustix::mm::mmap(
                std::ptr::null_mut(),
                size,
                rustix::mm::ProtFlags::READ,
                rustix::mm::MapFlags::PRIVATE,
                &fd,
                0,
            )
        };
        let format_table = match format_table {
            Ok(ptr) => ptr,
            Err(_) => {
                self.log(
                    BackendLogLevel::Error,
                    "zwp_linux_dmabuf_v1: Failed to mmap the format table",
                );
                return;
            }
        };

        // SAFETY: the mapping above is `size` readable bytes.
        let bytes = unsafe { std::slice::from_raw_parts(format_table as *const u8, size) };
        let formats = parse_format_table(bytes);
        // SAFETY: `format_table` is the mapping of `size` bytes made above, and `bytes` is not used after this.
        let _ = unsafe { rustix::mm::munmap(format_table, size) };
        // the table's fd is closed here.
        drop(fd);

        for &(drm_format, modifier) in &formats {
            let mod_name = drm_get_format_modifier_name(modifier);
            self.log(
                BackendLogLevel::Debug,
                &format!(
                    "zwp_linux_dmabuf_v1: Got format {} with modifier {}",
                    fourcc_to_name(drm_format),
                    mod_name.as_deref().unwrap_or("UNKNOWN")
                ),
            );

            self.dmabuf_formats
                .with_mut(|list| merge_format(list, drm_format, modifier));
        }

        self.feedback.borrow_mut().table = formats;
    }

    /// HyperWM: the end of one feedback batch; the formats of the tranches
    /// on the main device are kept and the tranche list starts over.
    fn on_feedback_done(&self) {
        let mut feedback = self.feedback.borrow_mut(); // leaf
        let tranches = std::mem::take(&mut feedback.tranches);
        let Some(main_device) = feedback.main_device else {
            return;
        };
        let mut formats = Vec::new();
        for tranche in tranches
            .iter()
            .filter(|t| t.target_device == Some(main_device))
        {
            for &index in &tranche.indices {
                if let Some(&(drm_format, modifier)) = feedback.table.get(index as usize) {
                    let known = formats.iter().any(|f: &DrmFormat| {
                        f.drm_format == drm_format && f.modifiers.contains(&modifier)
                    });
                    if !known {
                        merge_format(&mut formats, drm_format, modifier);
                    }
                }
            }
        }
        feedback.main_device_formats = formats;
    }

    /// HyperWM: the host connection failed (see the header).
    fn on_host_error(&self, display: &Connection, error: io::Error) {
        if self.disconnected.get() {
            return;
        }
        self.disconnected.set(true);

        match display.protocol_error() {
            Some(protocol) => self.log(
                BackendLogLevel::Error,
                &format!(
                    "Wayland backend: the host compositor sent a protocol error: {} (object {} of interface {}, code {})",
                    protocol.message,
                    protocol.id,
                    protocol.interface.map_or("unknown", |i| i.name),
                    protocol.code
                ),
            ),
            None => self.log(
                BackendLogLevel::Error,
                &format!(
                    "Wayland backend: lost the connection to the host compositor: {}",
                    error
                ),
            ),
        }

        for output in self.outputs.snapshot() {
            output.destroy();
        }
        self.keyboards.clear();
        self.pointers.clear();
        self.idle_callbacks.clear();

        // The consumer drops the fd from its loop at the next idle dispatch.
        if let Some(core) = self.backend.try_pin() {
            let core_wp = self.backend.clone();
            core.add_idle_event(make_idle_fn(move || {
                if let Some(core) = core_wp.try_pin() {
                    core.events.poll_fds_changed.emit(());
                }
            }));
        }
    }
}

impl Object for WaylandBackend {
    /// Releases the resources of the wayland backend.
    fn destructor(&self) {
        self.outputs.clear();
        self.keyboards.clear();
        self.pointers.clear();
        self.idle_callbacks.clear();

        let old = {
            let mut state = self.wayland_state.borrow_mut(); // leaf
            (
                std::mem::take(&mut state.dmabuf_feedback),
                std::mem::take(&mut state.dmabuf),
                std::mem::take(&mut state.shm),
                std::mem::take(&mut state.compositor),
                std::mem::take(&mut state.xdg),
                std::mem::take(&mut state.seat),
                std::mem::take(&mut state.registry),
            )
        };
        // dropped in reset order
        let (feedback, dmabuf, shm, compositor, xdg, seat, registry) = old;
        drop(feedback);
        drop(dmabuf);
        drop(shm);
        drop(compositor);
        drop(xdg);
        drop(seat);
        drop(registry);

        let display = self.wayland_state.borrow_mut().display.take();
        if let Some(display) = display {
            display.disconnect();
            drop(display);
        }

        let fd = self.drm_state.borrow_mut().fd.take();
        drop(fd);
    }
}

hyperwm_utils::impl_castable!(WaylandBackend: dyn IBackendImplementation);

impl IBackendImplementation for WaylandBackend {
    fn type_(&self) -> BackendType {
        BackendType::Wayland
    }

    fn start(&self) -> bool {
        self.log(BackendLogLevel::Debug, "Starting the Wayland backend!");

        let connect = self.backend.pin().options.borrow().wayland_connect.clone();
        let display = match connect {
            Some(connect) => connect().and_then(Connection::connect_to_fd),
            None => Connection::connect(None),
        };

        let Ok(display) = display else {
            self.log(
                BackendLogLevel::Error,
                "Wayland backend cannot start: wl_display_connect failed (is a wayland compositor running?)",
            );
            return false;
        };
        self.wayland_state.borrow_mut().display = Some(display.clone());

        let xdg_current_desktop = std::env::var("XDG_CURRENT_DESKTOP").ok();
        self.log(
            BackendLogLevel::Debug,
            &format!(
                "Connected to a wayland compositor: {}",
                xdg_current_desktop
                    .as_deref()
                    .unwrap_or("unknown (XDG_CURRENT_DEKSTOP unset?)")
            ),
        );

        let display_wrapper = wayland::CcWlDisplay::new(display.display().create_wrapper());
        let Some(registry) = display_wrapper
            .send_get_registry()
            .map(wayland::CcWlRegistry::new)
        else {
            // libwayland cannot fail here; a dead connection fails the start like a missing global.
            self.log(
                BackendLogLevel::Error,
                "Wayland backend cannot start: Missing protocols",
            );
            return false;
        };
        self.wayland_state.borrow_mut().registry = registry.clone();

        self.log(
            BackendLogLevel::Debug,
            &format!("Got registry at 0x{:x}", registry.addr()),
        );

        let this = self.self_.get();
        registry.set_global(move |r, id, name, version| {
            if let Some(this) = this.try_pin() {
                this.on_global(r, id, name, version);
            }
        });
        let this = self.self_.get();
        registry.set_global_remove(move |_r, id| {
            if let Some(this) = this.try_pin() {
                this.log(BackendLogLevel::Debug, &format!("Global {} removed", id));
            }
        });

        let _ = display.roundtrip();

        let missing = {
            let state = self.wayland_state.borrow(); // leaf
            !state.xdg.valid()
                || !state.compositor.valid()
                || !state.seat.valid()
                || !state.dmabuf.valid()
                || state.dmabuf_failed
                || !state.shm.valid()
        };
        if missing {
            self.log(
                BackendLogLevel::Error,
                "Wayland backend cannot start: Missing protocols",
            );
            return false;
        }

        self.dispatch_events();

        self.create_output("");

        true
    }

    fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        // a backend whose host connection failed withdraws its fd (see the header).
        if self.disconnected.get() {
            return Vec::new();
        }
        let Some(display) = self.connection() else {
            return Vec::new();
        };

        let this = self.self_.get();
        vec![make_shared(PollFd {
            fd: display.get_fd().as_raw_fd(),
            on_signal: Some(Rc::new(move || {
                if let Some(this) = this.try_pin() {
                    this.dispatch_events();
                }
            })),
        })]
    }

    fn drm_fd(&self) -> RawFd {
        self.drm_state
            .borrow()
            .fd
            .as_ref()
            .map_or(-1, |fd| fd.as_raw_fd())
    }

    fn dispatch_events(&self) -> bool {
        if self.disconnected.get() {
            return true;
        }
        let Some(display) = self.connection() else {
            return true;
        };

        let _ = display.flush();

        if display.prepare_read().is_ok() {
            let _ = display.read_events();
            let _ = display.dispatch_pending();
        } else {
            let _ = display.dispatch();
        }

        loop {
            let ret = display.dispatch_pending();
            let _ = display.flush();
            if !matches!(ret, Ok(n) if n > 0) {
                break;
            }
        }

        // a fatal connection error ends the backend's outputs and devices (see the header).
        if let Some(error) = display.get_error() {
            self.on_host_error(&display, error);
            return true;
        }

        // dispatch frames
        if self.backend.pin().ready.get() {
            // the list is taken before the callbacks run, so callbacks queued meanwhile wait for the next dispatch.
            let callbacks = self.idle_callbacks.take();
            for f in &callbacks {
                f();
            }
            drop(callbacks);
        }

        true
    }

    fn capabilities(&self) -> u32 {
        BACKEND_CAPABILITY_POINTER
    }

    fn on_ready(&self) {
        let outputs = self.outputs.snapshot();
        for o in outputs {
            if !self.outputs.any(|x| *x == o) {
                continue;
            }

            o.base.swapchain.set(Swapchain::create(
                self.backend.pin().primary_allocator.get(),
                upcast!(self.self_.lock(), dyn IBackendImplementation),
            ));
            if !o.base.swapchain.valid() {
                self.log(
                    BackendLogLevel::Error,
                    &format!(
                        "Output {} failed: swapchain creation failed",
                        o.base.name.get()
                    ),
                );
                continue;
            }
            o.apply_configure();
        }
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        // the formats of the main device's tranches when the host sent them (see the header).
        let main_device_formats = self.feedback.borrow().main_device_formats.clone();
        if !main_device_formats.is_empty() {
            return main_device_formats;
        }
        self.dmabuf_formats.get()
    }

    fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        self.get_render_formats()
    }

    fn create_output(&self, name: &str) -> bool {
        let mut output_name = name.to_string();
        if output_name.is_empty() {
            // skip past any auto-name slots already claimed by an explicit createOutput,
            // so we never hand out a duplicate WAYLAND-N (see #185).
            loop {
                let id = self.last_output_id.get() + 1;
                self.last_output_id.set(id);
                output_name = format!("WAYLAND-{}", id);
                if !self.outputs.any(|o| *o.base.name.borrow() == output_name) {
                    break;
                }
            }
        } else if self.outputs.any(|o| *o.base.name.borrow() == output_name) {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Wayland: refusing to create output {}, name already in use",
                    output_name
                ),
            );
            return false;
        }

        let backend = self.self_.get();
        let o = make_shared_cyclic(|this| WaylandOutput::new(this, &output_name, backend));
        self.outputs.push(o.clone());
        o.self_.set(o.downgrade());
        if self.backend.pin().ready.get() {
            o.base.swapchain.set(Swapchain::create(
                self.backend.pin().primary_allocator.get(),
                upcast!(self.self_.lock(), dyn IBackendImplementation),
            ));
        }
        // Start the configure handshake even when there is no other host traffic.
        self.flush();
        true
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
        // creation already attempts to use the rendernode, so just return same fd as drmFD().
        self.drm_fd()
    }
}

#[cfg(test)]
mod tests {
    //! Pure helpers; the backend against an in-process host is tested in
    //! `tests/wayland.rs` and `tests/simple_window.rs`.

    use super::*;

    #[test]
    fn shm_format_maps_the_two_drm_codes_that_differ() {
        // wayland.xml: argb8888 = 0, xrgb8888 = 1; every other wl_shm code is the fourcc.
        assert_eq!(shm_format_from_drm(DRM_FORMAT_ARGB8888).0, 0);
        assert_eq!(shm_format_from_drm(DRM_FORMAT_XRGB8888).0, 1);
        let abgr = hyperwm_drm::DRM_FORMAT_ABGR8888;
        assert_eq!(shm_format_from_drm(abgr).0, abgr);
    }

    #[test]
    fn format_table_entries_are_16_bytes_with_padding() {
        let mut table = Vec::new();
        for (format, modifier) in [(0x3432_5258u32, 0u64), (0x3432_5258, 0x0100_0000_0000_0001)] {
            table.extend_from_slice(&format.to_ne_bytes());
            table.extend_from_slice(&[0xAA; 4]);
            table.extend_from_slice(&modifier.to_ne_bytes());
        }
        // a trailing partial entry is ignored (size / 16 entries)
        table.extend_from_slice(&[1, 2, 3]);
        assert_eq!(
            parse_format_table(&table),
            vec![(0x3432_5258, 0), (0x3432_5258, 0x0100_0000_0000_0001)]
        );
    }

    #[test]
    fn formats_merge_per_fourcc_in_table_order() {
        let mut formats = Vec::new();
        merge_format(&mut formats, 1, 10);
        merge_format(&mut formats, 2, 20);
        merge_format(&mut formats, 1, 11);
        merge_format(&mut formats, 1, 10);
        assert_eq!(
            formats,
            vec![
                DrmFormat {
                    drm_format: 1,
                    modifiers: vec![10, 11, 10]
                },
                DrmFormat {
                    drm_format: 2,
                    modifiers: vec![20]
                },
            ]
        );
    }

    #[test]
    fn dev_t_arrays_must_be_eight_bytes() {
        assert_eq!(std::mem::size_of::<rustix::fs::Dev>(), 8);
        let dev = rustix::fs::makedev(226, 128) as u64;
        assert_eq!(dev_from_array(&dev.to_ne_bytes()), Some(dev));
        assert_eq!(dev_from_array(&[0; 4]), None);
    }

    #[test]
    fn modifiers_split_into_halves() {
        assert_eq!(modifier_halves(0x0100_0000_0000_0002), (0x0100_0000, 2));
        assert_eq!(
            modifier_halves(0x00ff_ffff_ffff_ffff),
            (0x00ff_ffff, 0xffff_ffff)
        );
    }

    #[test]
    fn shm_files_have_the_requested_size() {
        let fd = allocate_shm_file(4096).expect("memfd");
        assert_eq!(rustix::fs::fstat(&fd).unwrap().st_size, 4096);
        assert!(
            rustix::io::fcntl_getfd(&fd)
                .unwrap()
                .contains(rustix::io::FdFlags::CLOEXEC)
        );
        write_all_at(&fd, &[1, 2, 3]).unwrap();
        let mut back = [0u8; 3];
        rustix::io::pread(&fd, &mut back, 0).unwrap();
        assert_eq!(back, [1, 2, 3]);
    }
}
