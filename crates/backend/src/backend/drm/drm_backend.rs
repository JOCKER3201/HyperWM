// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The DRM backend is split by owner; see drm.rs.
// The constructor's session listener captures `this`, so the backend is built
// with `new(this, backend)` through `make_shared_cyclic`.
// Udev enumeration and devices are hypertk-uevent's `Enumerate`/`Device` on the
// session's `Udev`; `open(2)` of a node goes through the session environment's
// `open_node` (docs/FOUNDATION.md, section 4.5).
// `HYPERWM_DRM_DEVICES` is applied by `explicit_gpu_order` (the explicit-list half
// of the GPU scan), which takes the variable's value.
// The session wait of `attempt` measures time with `Instant` (monotonic).
// Scope guards around resource initialisation are an explicit rollback after the
// body; libdrm's `drmModeFree*` calls are not needed.
// Erase predicates that call out (GPU removal, the unplugged-connector cleanup of
// `scan_connectors`) run their calls first and then erase by identity, in the
// same order.
// `on_ready` creates no throwaway GBM allocator before the renderer: that GBM
// device existed for an EGL renderer, and the Vulkan renderer (drm/renderer.rs)
// opens its device from the DRM fd itself.

//! The DRM backend: discovery of GPUs, resources and outputs.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::os::fd::{IntoRawFd, RawFd};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hypertk_uevent::{Device, Enumerate, Udev};
use hyperwm_drm::{
    DRM_CAP_ADDFB2_MODIFIERS, DRM_CAP_ASYNC_PAGE_FLIP, DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP,
    DRM_CAP_CRTC_IN_VBLANK_EVENT, DRM_CAP_CURSOR_HEIGHT, DRM_CAP_CURSOR_WIDTH, DRM_CAP_PRIME,
    DRM_CAP_SYNCOBJ_TIMELINE, DRM_CAP_TIMESTAMP_MONOTONIC, DRM_CLIENT_CAP_ATOMIC,
    DRM_CLIENT_CAP_UNIVERSAL_PLANES, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR,
    DRM_MODE_CONNECTED, DRM_MODE_CONNECTOR_DSI, DRM_MODE_CONNECTOR_EDP, DRM_MODE_CONNECTOR_LVDS,
    DRM_PLANE_TYPE_CURSOR, DRM_PLANE_TYPE_PRIMARY, DRM_PRIMARY_MINOR_NAME, DRM_PRIME_CAP_IMPORT,
    drm_drop_master, drm_get_cap, drm_get_device_name_from_fd2, drm_get_version, drm_is_master,
    drm_mode_get_connector, drm_mode_get_crtc, drm_mode_get_plane, drm_mode_get_plane_resources,
    drm_mode_get_resources, drm_set_client_cap,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::string::VarList;
use hyperwm_utils::upcast;

use crate::allocator::allocator::IAllocator;
use crate::allocator::drm_dumb::DrmDumbAllocator;
use crate::allocator::swapchain::{Swapchain, SwapchainOptions};
use crate::backend::backend::{
    BACKEND_CAPABILITY_POINTER, Backend, BackendGpuDriver, BackendLogLevel, BackendType,
    IBackendImplementation, PollFd,
};
use crate::backend::drm::drm::{
    DrmBackend, DrmBackendListeners, DrmBackendProps, DrmConnector, DrmConnectorCommitData,
    DrmCrtc, DrmFb, DrmPlane, DrmRendererState, IDrmImplementation,
};
use crate::backend::drm::drm_color::should_submit_ctm;
use crate::backend::drm::impl_::atomic::DrmAtomicImpl;
use crate::backend::drm::impl_::legacy::DrmLegacyImpl;
use crate::backend::drm::props::get_drm_crtc_props;
use crate::backend::drm::renderer::DrmRenderer;
use crate::backend::misc::DrmFormat;
use crate::backend::session::{Session, SessionDevice, SessionDeviceChangeEventType};
use crate::backend_trace;
use crate::buffer::buffer::IBuffer;
use crate::output::output::{IOutput, OutputMode, StateEvent};
use crate::utils::shared::{borrow_fd, env_enabled};

impl Object for DrmBackend {
    fn destructor(&self) {
        self.stop_commit_thread();

        for i in 0..self.connectors.len() {
            let conn = self.connectors.at(i);
            conn.disconnect();
            drop(conn);
            // resetting the connector: the vector keeps a null entry
            let old = self.connectors.with_mut(|v| std::mem::take(&mut v[i]));
            drop(old);
        }

        let allocator = self.renderer_state.borrow().allocator.clone();
        if allocator.valid() {
            allocator.destroy_buffers();
        }
        drop(allocator);

        let old = std::mem::take(&mut self.renderer_state.borrow_mut().renderer);
        drop(old);
        let old = std::mem::take(&mut self.renderer_state.borrow_mut().allocator);
        drop(old);

        // member destruction order: the members are destroyed in reverse declaration order while `this` is still reachable
        // (the framebuffers on the planes reach the backend and its gpu from the framebuffer destructor), so the members whose drop calls out go here.
        let old = self.listeners.replace(DrmBackendListeners::default());
        drop(old);
        let old = self.dumb_allocator.take();
        drop(old);
        let old = self.async_commits.take();
        drop(old);
        let old = self.commit_thread.take();
        drop(old);
        let old = self.connectors.take();
        drop(old);
        let old = self.planes.take();
        drop(old);
        let old = self.crtcs.take();
        drop(old);
        let old = self.impl_.take();
        drop(old);
        let old = self.gpu.take();
        drop(old);
    }
}

/// `enum_drm_cards`: an enumerator over the `drm` subsystem's `card*` devices.
pub(crate) fn enum_drm_cards(udev: &Udev) -> Option<Enumerate> {
    let mut enumerate = Enumerate::new(udev);

    enumerate.add_match_subsystem("drm");
    // https://github.com/wulf7/libudev-devd/issues/11
    enumerate.add_match_property("DEVTYPE", "drm_minor");
    enumerate.add_match_sysname(&format!("{}[0-9]*", DRM_PRIMARY_MINOR_NAME));

    if enumerate.scan_devices().is_err() {
        return None;
    }

    Some(enumerate)
}

pub(crate) fn gpu_num_builtin_panels(gpu: &Sp<SessionDevice>) -> i32 {
    let Some(fd) = borrow_fd(gpu.fd.get()) else {
        return 0;
    };
    let Ok(resources) = drm_mode_get_resources(fd) else {
        return 0;
    };

    let mut num = 0;
    for &id in &resources.connectors {
        let Ok(drm_conn) = drm_mode_get_connector(fd, id) else {
            continue;
        };

        if drm_conn.connection == DRM_MODE_CONNECTED
            && (drm_conn.connector_type == DRM_MODE_CONNECTOR_LVDS
                || drm_conn.connector_type == DRM_MODE_CONNECTOR_EDP
                || drm_conn.connector_type == DRM_MODE_CONNECTOR_DSI)
        {
            num += 1;
        }
    }

    num
}

/// The explicit-list half of `scan_gp_us`: the indices into `device_paths` of
/// the devices `HYPERWM_DRM_DEVICES` (`explicit_gpus`) names, in its order.
pub(crate) fn explicit_gpu_order(
    log: &dyn Fn(BackendLogLevel, String),
    explicit_gpus: &str,
    device_paths: &[String],
) -> Vec<usize> {
    let mut vec_devices = Vec::new();

    log(
        BackendLogLevel::Debug,
        format!("drm: Explicit device list {}", explicit_gpus),
    );
    let mut explicit_devices = VarList::new(explicit_gpus, 0, ':', true);

    // Iterate over GPUs and canonicalize the paths
    explicit_devices.map(|d| {
        let canonical_file_path = std::fs::canonicalize(&*d);

        // If there is an error, log and continue.
        // TODO: Verify that the path is a valid DRM device. (https://gitlab.freedesktop.org/wlroots/wlroots/-/blob/master/backend/session/session.c?ref_type=heads#L369-387)
        let Ok(canonical_file_path) = canonical_file_path else {
            log(
                BackendLogLevel::Error,
                format!("drm: Failed to canonicalize path {}", d),
            );
            return;
        };

        *d = canonical_file_path.to_string_lossy().into_owned();
    });

    for d in explicit_devices.iter() {
        let mut found = false;
        for (i, vd) in device_paths.iter().enumerate() {
            let canonical_file_path = match std::fs::canonicalize(vd) {
                Ok(path) => path,
                Err(_) => {
                    log(
                        BackendLogLevel::Error,
                        format!("drm: Failed to canonicalize path {}", d),
                    );
                    Path::new(vd).to_path_buf()
                }
            };

            if canonical_file_path == Path::new(d) {
                vec_devices.push(i);
                found = true;
                break;
            }
        }

        if found {
            log(
                BackendLogLevel::Debug,
                format!("drm: Explicit device {} found", d),
            );
        } else {
            log(
                BackendLogLevel::Error,
                format!("drm: Explicit device {} not found", d),
            );
        }
    }

    vec_devices
}

pub(crate) fn scan_gpus(backend: Sp<Backend>) -> Vec<Sp<SessionDevice>> {
    let session = backend.session.get();
    let Some(udev) = session.udev_handle.get() else {
        backend.log(
            BackendLogLevel::Error,
            "drm: couldn't enumerate gpus with udev",
        );
        return Vec::new();
    };
    let enumerate = enum_drm_cards(&udev);

    let Some(enumerate) = enumerate else {
        backend.log(
            BackendLogLevel::Error,
            "drm: couldn't enumerate gpus with udev",
        );
        return Vec::new();
    };

    if enumerate.list_entries().is_empty() {
        backend.log(BackendLogLevel::Error, "drm: No gpus in scanGPUs.");
        return Vec::new();
    }

    let mut devices: VecDeque<Sp<SessionDevice>> = VecDeque::new();

    let mut max_builtin_panels = 0;
    let mut max_builtin_panels_gpu: Sp<SessionDevice> = Sp::null();

    for entry in enumerate.list_entries() {
        let path = entry.name();
        let Ok(device) = Device::new_from_syspath(&udev, path) else {
            backend.log(
                BackendLogLevel::Warning,
                &format!("drm: Skipping device {}", path),
            );
            continue;
        };

        backend.log(
            BackendLogLevel::Debug,
            &format!("drm: Enumerated device {}", path),
        );

        let seat = device.property_value("ID_SEAT").unwrap_or("seat0");

        let seat_name = session.seat_name.get();
        if !seat_name.is_empty() && seat_name != seat {
            backend.log(
                BackendLogLevel::Warning,
                &format!(
                    "drm: Skipping device {} because seat {} doesn't match our {}",
                    path, seat, seat_name
                ),
            );
            continue;
        }

        let pci_device = device.parent_with_subsystem_devtype("pci", None);
        let mut is_boot_vga = false;
        if let Some(pci_device) = pci_device {
            let id = pci_device.sysattr_value("boot_vga");
            is_boot_vga = id.as_deref() == Some("1");
        }

        let Some(devnode) = device.devnode() else {
            backend.log(
                BackendLogLevel::Error,
                &format!("drm: Skipping device {}, no devnode", path),
            );
            continue;
        };

        let session_device = SessionDevice::open_if_kms(session.clone(), devnode);
        if !session_device.valid() {
            backend.log(
                BackendLogLevel::Error,
                &format!("drm: Skipping device {}, not a KMS device", path),
            );
            continue;
        }

        session_device.resolve_matching_render_node(Some(&device));

        if is_boot_vga {
            devices.push_front(session_device.clone());
        } else {
            devices.push_back(session_device.clone());
        }

        let num_builtin_panels = gpu_num_builtin_panels(&session_device);
        backend.log(
            BackendLogLevel::Trace,
            &format!(
                "drm: Device {} has {} builtin {}",
                session_device.path.get(),
                num_builtin_panels,
                if num_builtin_panels == 1 {
                    "panel"
                } else {
                    "panels"
                }
            ),
        );
        if num_builtin_panels > max_builtin_panels {
            max_builtin_panels_gpu = session_device;
            max_builtin_panels = num_builtin_panels;
        }
    }

    let mut vec_devices = Vec::new();

    let explicit_gpus = std::env::var_os("HYPERWM_DRM_DEVICES");
    if let Some(explicit_gpus) = explicit_gpus {
        let paths: Vec<String> = devices.iter().map(|d| d.path.get()).collect();
        let log = |level: BackendLogLevel, msg: String| backend.log(level, &msg);
        for i in explicit_gpu_order(&log, &explicit_gpus.to_string_lossy(), &paths) {
            vec_devices.push(devices[i].clone());
        }
    } else {
        if max_builtin_panels_gpu.valid() && devices.front() != Some(&max_builtin_panels_gpu) {
            devices.retain(|d| *d != max_builtin_panels_gpu);
            devices.push_front(max_builtin_panels_gpu.clone());
        }
        for d in &devices {
            vec_devices.push(d.clone());
        }
    }

    vec_devices
}

impl DrmBackend {
    /// Creates the DRM backend.
    pub(crate) fn new(this: &Wp<DrmBackend>, backend: Sp<Backend>) -> DrmBackend {
        let s = DrmBackend {
            self_: Mut::new(Wp::default()),
            idle_callbacks: Mut::new(Vec::new()),
            gpu_name: Mut::new(String::new()),
            gpu: Mut::new(Sp::default()),
            impl_: Mut::new(Sp::default()),
            primary: Mut::new(Wp::default()),
            renderer_state: Mut::new(DrmRendererState::default()),
            renderer_required: Mut::new(true),
            driver: Mut::new(BackendGpuDriver::Unknown),
            backend: Mut::new(backend.downgrade()),
            crtcs: Mut::new(Vec::new()),
            planes: Mut::new(Vec::new()),
            connectors: Mut::new(Vec::new()),
            formats: Mut::new(Vec::new()),
            gl_formats: Mut::new(Vec::new()),
            last_page_flip_id: Mut::new(0),
            last_async_owner_id: Mut::new(0),
            pending_async_commit_events: Mut::new(0),
            commit_thread: Mut::new(Default::default()),
            async_commits: Mut::new(HashMap::new()),
            commit_lead_time: Mut::new(Duration::from_micros(2000)),
            dumb_allocator: Mut::new(Sp::default()),
            cpu_copy_fallback: Mut::new(false),
            atomic: Mut::new(false),
            drm_props: Mut::new(DrmBackendProps::default()),
            listeners: Mut::new(DrmBackendListeners::default()),
        };

        let this = this.clone();
        let listener = s
            .backend
            .pin()
            .session
            .pin()
            .events
            .change_active
            .listen(move |_| {
                let this = this.pin();
                if this.backend.pin().session.pin().active.get() {
                    // session got activated, we need to restore
                    this.restore_after_vt();
                } else {
                    for connector in this.connectors.snapshot() {
                        let output = connector.output.get();
                        if output.valid() {
                            this.cancel_async_output(&output, true);
                        }
                        connector.invalidate_frame();
                    }
                }
            });
        s.listeners.borrow_mut().session_activate = listener;

        s
    }

    /// `attempt`: one DRM backend per usable GPU.
    pub(crate) fn attempt(backend: Sp<Backend>) -> Vec<Sp<DrmBackend>> {
        if !backend.session.valid() {
            backend.session.set(Session::attempt(backend.clone()));
        }

        if !backend.session.valid() {
            backend.log(BackendLogLevel::Error, "Failed to open a session");
            return Vec::new();
        }

        if !backend.session.pin().active.get() {
            backend.log(
                BackendLogLevel::Debug,
                "Session is not active, waiting for 5s",
            );

            let started = Instant::now();

            while !backend.session.pin().active.get() {
                std::thread::sleep(Duration::from_millis(250));
                backend.session.pin().dispatch_pending_events_async();

                if started.elapsed().as_millis() >= 5000 {
                    backend.log(BackendLogLevel::Debug, "Session timeout reached");
                    break;
                }
            }

            if !backend.session.pin().active.get() {
                backend.log(
                    BackendLogLevel::Debug,
                    "Session could not be activated in time",
                );
                return Vec::new();
            }
        }

        let gpus = scan_gpus(backend.clone());

        if gpus.is_empty() {
            backend.log(
                BackendLogLevel::Error,
                "drm: Found no gpus to use, cannot continue",
            );
            return Vec::new();
        }

        backend.log(
            BackendLogLevel::Debug,
            &format!("drm: Found {} GPUs", gpus.len()),
        );

        let mut backends: Vec<Sp<DrmBackend>> = Vec::new();
        let mut new_primary: Sp<DrmBackend> = Sp::null();

        for gpu in &gpus {
            let drm_backend = make_shared_cyclic(|this| DrmBackend::new(this, backend.clone()));
            drm_backend.self_.set(drm_backend.downgrade());

            if !drm_backend.register_gpu(gpu.clone(), new_primary.clone()) {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("drm: Failed to register gpu {}", gpu.path.get()),
                );
                continue;
            } else {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!("drm: Registered gpu {}", gpu.path.get()),
                );
            }

            // TODO: consider listening for new devices
            // But if you expect me to handle gpu hotswaps you are probably insane LOL

            if !drm_backend.check_features() {
                backend.log(BackendLogLevel::Error, "drm: Failed checking features");
                continue;
            }

            if !drm_backend.init_resources() {
                backend.log(BackendLogLevel::Error, "drm: Failed initializing resources");
                continue;
            }

            backend.log(
                BackendLogLevel::Debug,
                &format!("drm: Basic init pass for gpu {}", gpu.path.get()),
            );

            drm_backend.grab_formats();

            drm_backend.recheck_outputs();

            if !new_primary.valid() {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!("drm: gpu {} becomes primary drm", gpu.path.get()),
                );
                new_primary = drm_backend.clone();
            }

            drm_backend
                .dumb_allocator
                .set(DrmDumbAllocator::create(gpu.fd.get(), backend.downgrade()));

            backends.push(drm_backend);

            // so that session can handle udev change/remove events for this gpu
            backend.session.pin().session_devices.push(gpu.clone());
        }

        backends
    }

    /// `from_gpu`: a backend for a hotplugged GPU.
    pub(crate) fn from_gpu(
        path: String,
        backend: Sp<Backend>,
        primary: Sp<DrmBackend>,
    ) -> Sp<DrmBackend> {
        let gpu = SessionDevice::open_if_kms(backend.session.get(), &path);
        if !gpu.valid() {
            return Sp::null();
        }

        let drm_backend = make_shared_cyclic(|this| DrmBackend::new(this, backend.clone()));
        drm_backend.self_.set(drm_backend.downgrade());

        if !drm_backend.register_gpu(gpu.clone(), primary) {
            backend.log(
                BackendLogLevel::Error,
                &format!("drm: Failed to register gpu {}", gpu.path.get()),
            );
            return Sp::null();
        } else {
            backend.log(
                BackendLogLevel::Debug,
                &format!("drm: Registered gpu {}", gpu.path.get()),
            );
        }

        if !drm_backend.check_features() {
            backend.log(BackendLogLevel::Error, "drm: Failed checking features");
            return Sp::null();
        }

        if !drm_backend.init_resources() {
            backend.log(BackendLogLevel::Error, "drm: Failed initializing resources");
            return Sp::null();
        }

        backend.log(
            BackendLogLevel::Debug,
            &format!("drm: Basic init pass for gpu {}", gpu.path.get()),
        );

        drm_backend.grab_formats();

        drm_backend
            .dumb_allocator
            .set(DrmDumbAllocator::create(gpu.fd.get(), backend.downgrade()));

        // so that session can handle udev change/remove events for this gpu
        backend.session.pin().session_devices.push(gpu);

        drm_backend
    }

    pub fn log(&self, level: BackendLogLevel, msg: &str) {
        if let Some(backend) = self.backend.try_pin() {
            backend.log(level, msg);
        }
    }

    pub fn session_active(&self) -> bool {
        self.backend.pin().session.pin().active.get()
    }

    pub(crate) fn restore_after_vt(&self) {
        let backend = self.backend.pin();
        backend.log(BackendLogLevel::Debug, "drm: Restoring after VT switch");

        // Clear stale page-flip bookkeeping for all connectors.
        // During S3 suspend the display hardware powers off, so any pending
        // page-flip completion events are lost. The handlePF() callback that
        // normally clears these flags will never fire. Without this reset,
        // commitState() rejects every frame with "Cannot commit when a
        // page-flip is awaiting" and scheduleFrame() returns early, leaving
        // outputs permanently black after resume.
        //
        // For VT switch this is also safe: pending events from the old session
        // are still queued in the fd buffer and will fire handlePF() after
        // restore, but isPageFlipPending is already false so the = false
        // assignment is a harmless no-op.
        for c in self.connectors.snapshot() {
            if c.sched.frame_in_flight() || c.sched.frame_running() {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Clearing stale page-flip state for {}",
                        c.sz_name.get()
                    ),
                );
                c.invalidate_frame();
            }
        }

        self.recheck_outputs();

        backend.log(BackendLogLevel::Debug, "drm: Rescanned connectors");

        let mut no_mode: Vec<Sp<DrmConnector>> = Vec::new();

        for c in self.connectors.snapshot() {
            let output = c.output.get();
            let crtc = c.crtc.get();
            if !crtc.valid() || !output.valid() {
                continue;
            }

            let state = output.output.state.state();

            let mut data = DrmConnectorCommitData {
                main_fb: Sp::null(),
                output_state: state.clone(),
                cursor_pos: output.cursor_pos.get(),
                cursor_hotspot: output.cursor_hotspot.get(),
                cursor_visible: output.cursor_visible.get(),
                modeset: true,
                blocking: true,
                flags: 0,
                test: false,
                enabled: state.enabled,
                committed: state.committed,
                hdr_metadata: Some(state.hdr_metadata),
                ..DrmConnectorCommitData::default()
            };

            let mode: Sp<OutputMode> = if state.custom_mode.valid() {
                state.custom_mode.clone()
            } else {
                state.mode.lock()
            };

            if !mode.valid() {
                backend.log(BackendLogLevel::Warning, "drm: Connector {} has output but state has no mode, will send a reset state event later.");
                no_mode.push(c);
                continue;
            }

            crtc.atomic.borrow_mut().ctm_state_known = false;

            if let Some(mode_info) = mode.mode_info {
                data.mode_info = mode_info;
            } else {
                data.calculate_mode(c.clone());
            }

            if should_submit_ctm(&c, &state, data.modeset) {
                data.ctm = Some(state.ctm);
            }

            if state.buffer.valid() {
                let mut drm_fb: Sp<DrmFb> = Sp::null();

                // If this backend requires blit (multi-GPU), the STATE.buffer was
                // rendered on a different GPU and cannot be directly imported here.
                // Skip the import and request a re-render through the proper blit pipeline.
                if !self.should_blit() {
                    let buf = state.buffer.clone();
                    let mut is_new = false;
                    drm_fb = DrmFb::create(buf, self.self_.get(), Some(&mut is_new));
                }

                if !drm_fb.valid() {
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!(
                            "drm: Buffer unavailable for crtc {} restore ({}), requesting re-render",
                            crtc.id.get(),
                            if self.should_blit() { "multi-gpu" } else { "import failed" }
                        ),
                    );
                    no_mode.push(c);
                    continue;
                }

                data.main_fb = drm_fb;
            }

            if crtc.pending_cursor.valid() {
                data.cursor_fb = crtc.pending_cursor.get();
            } else if crtc.cursor.valid() {
                data.cursor_fb = crtc.cursor.pin().front.get(); // a consumed pending cursor lives on the plane
            }

            if data.cursor_fb.valid()
                && (data.cursor_fb.dead.get()
                    || data.cursor_fb.buffer.pin().dmabuf().modifier == DRM_FORMAT_MOD_INVALID)
            {
                data.cursor_fb = Sp::null();
            }

            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Restoring crtc {} with clock {} hdisplay {} vdisplay {} vrefresh {}",
                    crtc.id.get(),
                    data.mode_info.clock,
                    data.mode_info.hdisplay,
                    data.mode_info.vdisplay,
                    data.mode_info.vrefresh
                ),
            );

            if !self.impl_.pin().commit(c.clone(), &mut data) {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("drm: crtc {} failed restore", crtc.id.get()),
                );
            }
        }

        for c in no_mode {
            let output = c.output.get();
            if !output.valid() {
                continue;
            }

            // tell the consumer to re-set a state because we had no mode
            output.output.events.state.emit(StateEvent::default());
        }
    }

    pub(crate) fn check_features(&self) -> bool {
        let backend = self.backend.pin();
        let fd = borrow_fd(self.gpu.pin().fd.get());
        // libdrm fails every call on an fd below zero with EBADF.
        let get_cap = |capability: u64| {
            fd.ok_or_else(|| {
                std::io::Error::from_raw_os_error(rustix::io::Errno::BADF.raw_os_error())
            })
            .and_then(|fd| drm_get_cap(fd, capability))
        };
        let set_client_cap = |capability: u64| {
            fd.ok_or_else(|| {
                std::io::Error::from_raw_os_error(rustix::io::Errno::BADF.raw_os_error())
            })
            .and_then(|fd| drm_set_client_cap(fd, capability, 1))
        };

        let cur_w = get_cap(DRM_CAP_CURSOR_WIDTH).unwrap_or(64);
        let cur_h = get_cap(DRM_CAP_CURSOR_HEIGHT).unwrap_or(64);

        self.drm_props.borrow_mut().cursor_size = Vector2D::new(cur_w as f64, cur_h as f64);

        if !get_cap(DRM_CAP_PRIME).is_ok_and(|cap| cap & DRM_PRIME_CAP_IMPORT != 0) {
            backend.log(
                BackendLogLevel::Error,
                "drm: DRM_PRIME_CAP_IMPORT unsupported",
            );
            return false;
        }

        if !get_cap(DRM_CAP_CRTC_IN_VBLANK_EVENT).is_ok_and(|cap| cap != 0) {
            backend.log(
                BackendLogLevel::Error,
                "drm: DRM_CAP_CRTC_IN_VBLANK_EVENT unsupported",
            );
            return false;
        }

        if !get_cap(DRM_CAP_TIMESTAMP_MONOTONIC).is_ok_and(|cap| cap != 0) {
            // the PRIME message is logged here
            backend.log(
                BackendLogLevel::Error,
                "drm: DRM_PRIME_CAP_IMPORT unsupported",
            );
            return false;
        }

        if set_client_cap(DRM_CLIENT_CAP_UNIVERSAL_PLANES).is_err() {
            backend.log(
                BackendLogLevel::Error,
                "drm: DRM_CLIENT_CAP_UNIVERSAL_PLANES unsupported",
            );
            return false;
        }

        self.drm_props.borrow_mut().supports_async_commit =
            get_cap(DRM_CAP_ASYNC_PAGE_FLIP).is_ok_and(|cap| cap == 1);
        self.drm_props.borrow_mut().supports_timelines =
            get_cap(DRM_CAP_SYNCOBJ_TIMELINE).is_ok_and(|cap| cap == 1);

        if env_enabled("HYPERWM_DRM_NO_MODIFIERS") {
            backend.log(
                BackendLogLevel::Warning,
                "drm: HYPERWM_DRM_NO_MODIFIERS enabled, disabling modifiers for DRM buffers.",
            );
            self.drm_props.borrow_mut().supports_add_fb2_modifiers = false;
        } else {
            self.drm_props.borrow_mut().supports_add_fb2_modifiers =
                get_cap(DRM_CAP_ADDFB2_MODIFIERS).is_ok_and(|cap| cap == 1);
        }

        if env_enabled("HYPERWM_DRM_NO_ATOMIC") {
            backend.log(
                BackendLogLevel::Warning,
                "drm: HYPERWM_DRM_NO_ATOMIC enabled, using the legacy drm iface",
            );
            self.impl_.set(upcast!(
                make_shared(DrmLegacyImpl::new(self.self_.lock())),
                dyn IDrmImplementation
            ));
        } else if set_client_cap(DRM_CLIENT_CAP_ATOMIC).is_err() {
            backend.log(
                BackendLogLevel::Warning,
                "drm: failed to set DRM_CLIENT_CAP_ATOMIC, falling back to legacy",
            );
            self.impl_.set(upcast!(
                make_shared(DrmLegacyImpl::new(self.self_.lock())),
                dyn IDrmImplementation
            ));
        } else {
            backend.log(
                BackendLogLevel::Debug,
                "drm: Atomic supported, using atomic for modesetting",
            );
            self.impl_.set(upcast!(
                make_shared(DrmAtomicImpl::new(self.self_.lock())),
                dyn IDrmImplementation
            ));
            self.drm_props.borrow_mut().supports_async_commit =
                get_cap(DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP).is_ok_and(|cap| cap == 1);
            self.atomic.set(true);
            if !self.init_commit_thread() {
                backend.log(
                    BackendLogLevel::Warning,
                    "drm: Failed to create the asynchronous commit worker",
                );
            }
        }

        let drm_props = self.drm_props.get();
        backend.log(
            BackendLogLevel::Debug,
            &format!(
                "drm: drmProps.supportsAsyncCommit: {}",
                drm_props.supports_async_commit
            ),
        );
        backend.log(
            BackendLogLevel::Debug,
            &format!(
                "drm: drmProps.supportsAddFb2Modifiers: {}",
                drm_props.supports_add_fb2_modifiers
            ),
        );
        backend.log(
            BackendLogLevel::Debug,
            &format!(
                "drm: drmProps.supportsTimelines: {}",
                drm_props.supports_timelines
            ),
        );

        // TODO: allow no-modifiers?

        true
    }

    pub(crate) fn init_resources(&self) -> bool {
        let backend = self.backend.pin();
        let fd = self.gpu.pin().fd.get();
        let Some(resources) = borrow_fd(fd).and_then(|fd| drm_mode_get_resources(fd).ok()) else {
            backend.log(BackendLogLevel::Error, "drm: drmModeGetResources failed");
            return false;
        };

        let body = || -> bool {
            backend.log(
                BackendLogLevel::Debug,
                &format!("drm: found {} CRTCs", resources.crtcs.len()),
            );

            for &crtc_id in &resources.crtcs {
                let crtc = make_shared(DrmCrtc::default());
                crtc.id.set(crtc_id);
                crtc.backend.set(self.self_.get());

                let Some(drm_crtc) =
                    borrow_fd(fd).and_then(|fd| drm_mode_get_crtc(fd, crtc_id).ok())
                else {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!("drm: drmModeGetCrtc for crtc {} failed", crtc_id),
                    );
                    return false;
                };

                crtc.legacy.borrow_mut().gamma_size = drm_crtc.gamma_size as i32;

                let mut props = crtc.props.get();
                if !get_drm_crtc_props(fd, crtc_id, &mut props) {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!("drm: getDRMCRTCProps for crtc {} failed", crtc_id),
                    );
                    return false;
                }
                crtc.props.set(props);

                self.crtcs.push(crtc);
            }

            if self.crtcs.len() > 32 {
                backend.log(
                    BackendLogLevel::Critical,
                    "drm: Cannot support more than 32 CRTCs",
                );
                return false;
            }

            let Some(plane_resources) =
                borrow_fd(fd).and_then(|fd| drm_mode_get_plane_resources(fd).ok())
            else {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: drmModeGetPlaneResources failed",
                );
                return false;
            };

            for &id in &plane_resources.planes {
                let Some(plane) = borrow_fd(fd).and_then(|fd| drm_mode_get_plane(fd, id).ok())
                else {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!("drm: drmModeGetPlane for plane {} failed", id),
                    );
                    return false;
                };

                let drm_plane = make_shared(DrmPlane::default());
                drm_plane.backend.set(self.self_.get());
                drm_plane.self_.set(drm_plane.downgrade());

                if !drm_plane.init(&plane) {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!("drm: DrmPlane::init for plane {} failed", id),
                    );
                    return false;
                }

                self.planes.push(drm_plane);
            }

            true
        };

        let success = body();

        // rollbackGuard
        if !success {
            self.crtcs.clear();
            self.planes.clear();
        }

        success
    }

    pub(crate) fn recheck_crtcs(&self) {
        if self.connectors.is_empty() || self.crtcs.is_empty() {
            return;
        }

        let backend = self.backend.pin();
        backend.log(BackendLogLevel::Debug, "drm: Rechecking CRTCs");

        let mut recheck: Vec<Sp<DrmConnector>> = Vec::new();
        let mut changed: Vec<Sp<DrmConnector>> = Vec::new();
        for c in self.connectors.snapshot() {
            if c.tiling_redundant.get() {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Skipping tiling-redundant connector {} from CRTC assignment",
                        c.sz_name.get()
                    ),
                );
                continue;
            }

            // disabled outputs release their RTCs so active outputs get priority
            if c.crtc.valid()
                && c.status.get() == DRM_MODE_CONNECTED
                && c.output.valid()
                && !c.output.pin().enabled_state.get()
            {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: {} is disabled, releasing crtc {}",
                        c.sz_name.get(),
                        c.crtc.pin().id.get()
                    ),
                );
                c.set_crtc(Sp::null());
            }

            if c.crtc.valid() && c.status.get() == DRM_MODE_CONNECTED {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Skipping connector {}, has crtc {} and is connected",
                        c.sz_name.get(),
                        c.crtc.pin().id.get()
                    ),
                );
                continue;
            }

            recheck.push(c.clone());
            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: connector {}, has crtc {}, will be rechecked",
                    c.sz_name.get(),
                    if c.crtc.valid() {
                        c.crtc.pin().id.get() as i32
                    } else {
                        -1
                    }
                ),
            );
        }

        let crtcs = self.crtcs.snapshot();
        for (i, crtc) in crtcs.iter().enumerate() {
            let mut taken = false;
            for c in self.connectors.snapshot() {
                if c.crtc.get() != *crtc {
                    continue;
                }

                if c.status.get() != DRM_MODE_CONNECTED && !c.tiling_redundant.get() {
                    continue;
                }

                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: slot {} crtc {} taken by {}, skipping",
                        i,
                        c.crtc.pin().id.get(),
                        c.sz_name.get()
                    ),
                );
                taken = true;
                break;
            }

            if taken {
                continue;
            }

            let mut assigned = false;

            // try to use a connected, enabled connector
            for c in recheck.clone() {
                if c.possible_crtcs.get() & (1 << i) == 0 {
                    continue;
                }

                if c.status.get() != DRM_MODE_CONNECTED {
                    continue;
                }

                // Pass 1 only assigns to enabled connectors
                let output = c.output.get();
                if output.valid() && !output.enabled_state.get() {
                    continue;
                }

                // deactivate old output
                if output.valid() && output.enabled_state.get() {
                    output.output.state.set_enabled(false);
                    if !output.commit() {
                        backend.log(
                            BackendLogLevel::Error,
                            &format!(
                                "drm: Failed to disable {} before reassigning its CRTC",
                                c.sz_name.get()
                            ),
                        );
                        continue;
                    }
                }

                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: connected slot {} crtc {} assigned to {}{}",
                        i,
                        crtc.id.get(),
                        c.sz_name.get(),
                        if c.crtc.valid() {
                            format!(" (old {})", c.crtc.pin().id.get())
                        } else {
                            String::new()
                        }
                    ),
                );
                c.set_crtc(crtc.clone());
                assigned = true;
                changed.push(c.clone());
                recheck.retain(|r| *r != c);
                break;
            }

            if !assigned {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!("drm: slot {} crtc {} unassigned", i, crtc.id.get()),
                );
            }
        }

        // Pass 2: assign remaining RTCs to disabled connectors as backup slots
        for (i, crtc) in crtcs.iter().enumerate() {
            let mut taken = false;
            for c in self.connectors.snapshot() {
                if c.crtc.get() == *crtc {
                    taken = true;
                    break;
                }
            }
            if taken {
                continue;
            }

            for c in recheck.clone() {
                if c.possible_crtcs.get() & (1 << i) == 0 {
                    continue;
                }
                if c.status.get() != DRM_MODE_CONNECTED {
                    continue;
                }
                if c.output.valid() && c.output.pin().enabled_state.get() {
                    continue;
                }

                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: backup slot {} crtc {} assigned to disabled {}",
                        i,
                        crtc.id.get(),
                        c.sz_name.get()
                    ),
                );
                c.set_crtc(crtc.clone());
                recheck.retain(|r| *r != c);
                break;
            }
        }

        for c in self.connectors.snapshot() {
            if c.status.get() == DRM_MODE_CONNECTED || c.tiling_redundant.get() {
                continue;
            }

            if c.crtc.valid() {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: {} is not connected, clearing stale crtc {}",
                        c.sz_name.get(),
                        c.crtc.pin().id.get()
                    ),
                );
            }
            c.set_crtc(Sp::null());
        }

        // tell the user to re-assign a valid mode etc, if needed
        for conn in changed {
            if conn.status.get() != DRM_MODE_CONNECTED && conn.output.valid() {
                conn.output
                    .pin()
                    .output
                    .events
                    .state
                    .emit(StateEvent::default());
            }
        }
    }

    pub(crate) fn grab_formats(&self) -> bool {
        // FIXME: do this properly maybe?
        true
    }

    pub(crate) fn register_gpu(&self, gpu: Sp<SessionDevice>, primary: Sp<DrmBackend>) -> bool {
        self.gpu.set(gpu);
        self.primary.set(primary.downgrade());

        let driver_from_name = |name: &str| -> BackendGpuDriver {
            if name == "i915" || name == "xe" {
                return BackendGpuDriver::Intel;
            }
            if name == "amdgpu" || name == "radeon" {
                return BackendGpuDriver::Amd;
            }
            if name == "nvidia-drm" {
                return BackendGpuDriver::Nvidia;
            }
            if name == "nouveau" {
                return BackendGpuDriver::Nouveau;
            }
            if name == "evdi" {
                return BackendGpuDriver::Evdi;
            }

            BackendGpuDriver::Unknown
        };

        let fd = borrow_fd(self.gpu.pin().fd.get());
        let drm_name = fd.and_then(|fd| drm_get_device_name_from_fd2(fd).ok());
        let drm_ver = fd.and_then(|fd| drm_get_version(fd).ok());

        self.gpu_name
            .set(drm_name.clone().unwrap_or_else(|| "unknown".to_string()));

        let drm_ver_name = drm_ver
            .as_ref()
            .map(|v| v.name.clone())
            .unwrap_or_else(|| "unknown".to_string());
        self.driver.set(driver_from_name(&drm_ver_name));
        if self.driver.get() == BackendGpuDriver::Evdi {
            // DisplayLink/evdi exposes KMS without a usable EGL renderer. Keep primary so its output swapchain stays LINEAR.
            self.renderer_required.set(false);
        }

        let backend = self.backend.pin();
        backend.log(
            BackendLogLevel::Debug,
            &format!(
                "drm: Starting backend for {}, with driver {}{}",
                drm_name.as_deref().unwrap_or("unknown"),
                drm_ver_name,
                if self.primary.valid() {
                    format!(" with primary {}", self.primary.pin().gpu.pin().path.get())
                } else {
                    String::new()
                }
            ),
        );

        let this = self.self_.get();
        let listener = self.gpu.pin().events.change.listen(move |e| {
            let this = this.pin();
            if e.type_ == SessionDeviceChangeEventType::Hotplug {
                this.backend.pin().log(
                    BackendLogLevel::Debug,
                    &format!("drm: Got a hotplug event for {}", this.gpu_name.get()),
                );
                this.recheck_outputs();
            } else if e.type_ == SessionDeviceChangeEventType::Lease {
                this.backend.pin().log(
                    BackendLogLevel::Debug,
                    &format!("drm: Got a lease event for {}", this.gpu_name.get()),
                );
                this.scan_leases();
            }
        });
        self.listeners.borrow_mut().gpu_change = listener;

        let this = self.self_.get();
        let listener = self.gpu.pin().events.remove.listen(move |_| {
            let this = this.pin();
            let backend = this.backend.pin();
            // the predicate calls out (drmFD), so the matching implementations are collected first and erased by identity.
            let this_fd = this.drm_fd();
            let removed: Vec<Sp<dyn IBackendImplementation>> = backend
                .implementations
                .snapshot()
                .into_iter()
                .filter(|impl_| impl_.drm_fd() == this_fd)
                .collect();
            backend
                .implementations
                .erase_if(|impl_| removed.iter().any(|r| r == impl_));
            drop(removed);
            backend.events.poll_fds_changed.emit(());
        });
        self.listeners.borrow_mut().gpu_remove = listener;

        true
    }

    pub fn type_(&self) -> BackendType {
        BackendType::Drm
    }

    pub(crate) fn mark_redundant_tiles(&self) {
        for conn in self.connectors.snapshot() {
            conn.parse_tile_info();
            conn.tiling_redundant.set(false);
        }

        let backend = self.backend.pin();

        let mut tile_groups: BTreeMap<u32, Vec<Sp<DrmConnector>>> = BTreeMap::new();
        for conn in self.connectors.snapshot() {
            if conn.status.get() != DRM_MODE_CONNECTED || conn.tile_info.get().group_id == 0 {
                continue;
            }
            tile_groups
                .entry(conn.tile_info.get().group_id)
                .or_default()
                .push(conn);
        }

        for (group_id, members) in &tile_groups {
            if members.len() <= 1 {
                continue;
            }

            let ti = members[0].tile_info.get();
            let full_width = ti.num_h_tile * ti.tile_h_size;
            let full_height = ti.num_v_tile * ti.tile_v_size;

            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Tile group {} has {} members, full tiled resolution {}x{}",
                    group_id,
                    members.len(),
                    full_width,
                    full_height
                ),
            );

            // check if any single connector already has the full tiled resolution,
            // meaning the driver handles tiling internally
            let mut full_res_conn: Sp<DrmConnector> = Sp::null();
            for conn in members {
                let max_mode = conn.max_mode.get();
                if max_mode.x >= full_width as f64 && max_mode.y >= full_height as f64 {
                    full_res_conn = conn.clone();
                    break;
                }
            }

            if !full_res_conn.valid() {
                continue;
            }

            for conn in members {
                if *conn == full_res_conn {
                    continue;
                }

                conn.tiling_redundant.set(true);
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Connector {} marked as tiling redundant (tile group {}, driver-managed by {})",
                        conn.sz_name.get(),
                        group_id,
                        full_res_conn.sz_name.get()
                    ),
                );
            }
        }
    }

    pub(crate) fn recheck_outputs(&self) {
        self.scan_connectors();
        self.mark_redundant_tiles();

        let backend = self.backend.pin();

        // disconnect now to possibly free up crtcs
        for conn in self.connectors.snapshot() {
            if conn.status.get() != DRM_MODE_CONNECTED && conn.output.valid() {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!("drm: Connector {} disconnected", conn.sz_name.get()),
                );
                conn.disconnect();
            }

            // also disconnect redundant tiled connectors that may have been previously connected
            if conn.tiling_redundant.get() && conn.output.valid() {
                backend.log(
                    BackendLogLevel::Debug,
                    &format!(
                        "drm: Disconnecting tiling-redundant connector {}",
                        conn.sz_name.get()
                    ),
                );
                conn.disconnect();
            }
        }

        self.recheck_crtcs();

        // now that crtcs are assigned, connect outputs
        for conn in self.connectors.snapshot() {
            if conn.status.get() == DRM_MODE_CONNECTED
                && !conn.output.valid()
                && !conn.tiling_redundant.get()
            {
                if !conn.crtc.valid() {
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!(
                            "drm: {} has no CRTC, deferring connection",
                            conn.sz_name.get()
                        ),
                    );
                    continue;
                }

                backend.log(
                    BackendLogLevel::Debug,
                    &format!("drm: Connector {} connected", conn.sz_name.get()),
                );

                let drm_conn = borrow_fd(self.gpu.pin().fd.get())
                    .and_then(|fd| drm_mode_get_connector(fd, conn.id.get()).ok());

                // ??? was valid 5 sec ago...
                let Some(drm_conn) = drm_conn else {
                    backend.log(
                        BackendLogLevel::Error,
                        &format!("drm: Connector {} couldn't be connected, drm connector id is no longer valid??", conn.sz_name.get()),
                    );
                    continue;
                };

                conn.connect(&drm_conn);
            }
        }

        if !self.update_secondary_renderer_state(None) {
            backend.log(
                BackendLogLevel::Error,
                &format!(
                    "drm: Failed to update renderer state for {}",
                    self.gpu.pin().path.get()
                ),
            );
        }
    }

    pub(crate) fn scan_connectors(&self) {
        let backend = self.backend.pin();
        let gpu_path = self.gpu.pin().path.get();
        backend.log(
            BackendLogLevel::Debug,
            &format!("drm: Scanning connectors for {}", gpu_path),
        );

        let fd = self.gpu.pin().fd.get();
        let Some(resources) = borrow_fd(fd).and_then(|fd| drm_mode_get_resources(fd).ok()) else {
            backend.log(
                BackendLogLevel::Error,
                &format!("drm: Scanning connectors for {} failed", gpu_path),
            );
            return;
        };

        for &connector_id in &resources.connectors {
            let drm_conn =
                borrow_fd(fd).and_then(|fd| drm_mode_get_connector(fd, connector_id).ok());

            backend.log(
                BackendLogLevel::Debug,
                &format!("drm: Scanning connector id {}", connector_id),
            );

            let Some(drm_conn) = drm_conn else {
                backend.log(
                    BackendLogLevel::Error,
                    &format!("drm: Failed to get connector id {}", connector_id),
                );
                continue;
            };

            let conn: Sp<DrmConnector>;
            let it = self.connectors.find(|e| e.id.get() == connector_id);
            match it {
                None => {
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!("drm: Initializing connector id {}", connector_id),
                    );
                    conn = make_shared(DrmConnector::default());
                    self.connectors.push(conn.clone());
                    conn.self_.set(conn.downgrade());
                    conn.backend.set(self.self_.get());
                    conn.id.set(connector_id);
                    if !conn.init(&drm_conn) {
                        backend.log(
                            BackendLogLevel::Error,
                            &format!("drm: Connector id {} failed initializing", connector_id),
                        );
                        let old = self.connectors.pop();
                        drop(old);
                        continue;
                    }
                }
                Some(found) => {
                    backend.log(
                        BackendLogLevel::Debug,
                        &format!("drm: Connector id {} already initialized", connector_id),
                    );
                    conn = found;
                }
            }

            conn.status.set(drm_conn.connection);

            let mut max_mode = Vector2D::default();
            for mode in &drm_conn.modes {
                max_mode.x = max_mode.x.max(mode.hdisplay as f64);
                max_mode.y = max_mode.y.max(mode.vdisplay as f64);
            }
            conn.max_mode.set(max_mode);

            if conn.crtc.valid() {
                conn.recheck_crtc_props();
            }

            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: Connector {} connection state: {}",
                    connector_id, drm_conn.connection as i32
                ),
            );
        }

        // cleanup hot unplugged connectors
        let mut unplugged: Vec<Sp<DrmConnector>> = Vec::new();
        for conn in self.connectors.snapshot() {
            if resources.connectors.contains(&conn.id.get()) {
                continue;
            }
            conn.disconnect();
            unplugged.push(conn);
        }
        self.connectors
            .erase_if(|conn| unplugged.iter().any(|u| u == conn));
        drop(unplugged);
    }

    pub fn start(&self) -> bool {
        true
    }

    pub fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        let this = self.self_.get();
        let mut fds = vec![make_shared(PollFd {
            fd: self.gpu.pin().fd.get(),
            on_signal: Some(Rc::new(move || {
                this.pin().dispatch_events();
            })),
        })];
        if self.commit_thread.valid() {
            let this = self.self_.get();
            fds.push(make_shared(PollFd {
                fd: self.commit_thread.pin().completion_fd(),
                on_signal: Some(Rc::new(move || {
                    this.pin().dispatch_commit_results();
                })),
            }));
        }
        fds
    }

    pub fn drm_fd(&self) -> RawFd {
        self.gpu.pin().fd.get()
    }

    pub fn drm_render_node_fd(&self) -> RawFd {
        self.gpu.pin().render_node_fd.get()
    }

    pub fn gpu_driver(&self) -> BackendGpuDriver {
        self.driver.get()
    }

    pub fn crtc_by_id(&self, id: u32) -> Sp<DrmCrtc> {
        self.crtcs.find(|c| c.id.get() == id).unwrap_or_default()
    }

    pub fn capabilities(&self) -> u32 {
        if self.get_cursor_formats().is_empty() {
            return 0;
        }
        BACKEND_CAPABILITY_POINTER
    }

    pub fn set_cursor(&self, _buffer: Sp<dyn IBuffer>, _hotspot: &Vector2D) -> bool {
        false
    }

    pub fn on_ready(&self) {
        let backend = self.backend.pin();
        backend.log(
            BackendLogLevel::Debug,
            &format!("drm: Connectors size2 {}", self.connectors.len()),
        );

        // init a drm renderer to gather gl formats.
        // if we are secondary, initMgpu will have done that
        if !self.primary.valid() && self.renderer_required.get() {
            // no throwaway GBM allocator on a reopened node here (see the file header).
            let gpu = self.gpu.get();
            let r = DrmRenderer::attempt(
                self.backend.lock(),
                if gpu.render_node_fd.get() >= 0 {
                    gpu.render_node_fd.get()
                } else {
                    gpu.fd.get()
                },
            );
            if !r.valid() {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: onReady: no renderer for gl formats",
                );
            } else {
                let formats = r.formats.get();
                backend_trace!(backend.log(
                    BackendLogLevel::Trace,
                    &format!("drm: onReady: gathered {} gl formats", formats.len())
                ));
                self.build_gl_formats(&formats);
                drop(r);
            }
        }

        for c in self.connectors.snapshot() {
            backend.log(
                BackendLogLevel::Debug,
                &format!("drm: onReady: connector {}", c.id.get()),
            );
            let output = c.output.get();
            if !output.valid() {
                continue;
            }

            backend.log(
                BackendLogLevel::Debug,
                &format!(
                    "drm: onReady: connector {} has output name {}",
                    c.id.get(),
                    output.output.name.get()
                ),
            );

            // swapchain has to be created here because allocator is absent in connect if not ready
            let primary_backend = if self.primary.valid() {
                self.primary.get()
            } else {
                self.self_.get()
            };
            output.output.swapchain.set(Swapchain::create(
                backend.primary_allocator.get(),
                upcast!(primary_backend.lock(), dyn IBackendImplementation),
            ));
            output
                .output
                .swapchain
                .pin()
                .reconfigure(&SwapchainOptions {
                    length: 0,
                    scanout: true,
                    multigpu: self.primary.valid(),
                    scanout_output: upcast!(output.downgrade(), dyn IOutput),
                    ..SwapchainOptions::default()
                }); // mark the swapchain for scanout
            output.output.needs_frame.set(true);

            backend
                .events
                .new_output
                .emit(upcast!(output.clone(), dyn IOutput));
        }

        if !self.update_secondary_renderer_state(None) {
            backend.log(
                BackendLogLevel::Error,
                &format!(
                    "drm: Failed to initialize renderer state for {}",
                    self.gpu.pin().path.get()
                ),
            );
        }
    }

    pub fn get_render_formats(&self) -> Vec<DrmFormat> {
        for p in self.planes.snapshot() {
            if p.type_.get() != DRM_PLANE_TYPE_PRIMARY {
                continue;
            }

            return p.formats.get();
        }

        Vec::new()
    }

    pub fn get_renderable_formats(&self) -> Vec<DrmFormat> {
        self.gl_formats.get()
    }

    pub fn get_cursor_formats(&self) -> Vec<DrmFormat> {
        for p in self.planes.snapshot() {
            if p.type_.get() != DRM_PLANE_TYPE_CURSOR {
                continue;
            }

            if self.primary.valid() {
                backend_trace!(self.backend.pin().log(
                    BackendLogLevel::Trace,
                    &format!(
                        "drm: getCursorFormats on secondary {}",
                        self.gpu.pin().path.get()
                    ),
                ));

                // this is a secondary GPU renderer. In order to receive buffers,
                // we'll force linear modifiers.
                // TODO: don't. Find a common maybe?
                let mut fmts = p.formats.get();
                for fmt in &mut fmts {
                    fmt.modifiers = vec![DRM_FORMAT_MOD_LINEAR];
                }
                return fmts;
            }

            return p.formats.get();
        }

        Vec::new()
    }

    pub fn create_output(&self, _name: &str) -> bool {
        false
    }

    pub fn get_non_master_fd(&self) -> RawFd {
        let backend = self.backend.pin();
        let open_node = backend.session_environment().open_node;
        let flags = (rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC).bits() as i32;
        let fd = match open_node(Path::new(&self.gpu_name.get()), flags) {
            Ok(fd) => fd,
            Err(_) => {
                backend.log(
                    BackendLogLevel::Error,
                    "drm: couldn't dupe fd for non master",
                );
                return -1;
            }
        };

        if drm_is_master(&fd) && drm_drop_master(&fd).is_err() {
            backend.log(
                BackendLogLevel::Error,
                "drm: couldn't drop master from duped fd",
            );
            drop(fd);
            return -1;
        }

        fd.into_raw_fd()
    }

    pub fn preferred_allocator(&self) -> Sp<dyn IAllocator> {
        self.backend.pin().primary_allocator.get()
    }

    pub fn get_allocators(&self) -> Vec<Sp<dyn IAllocator>> {
        vec![
            self.backend.pin().primary_allocator.get(),
            upcast!(self.dumb_allocator.get(), dyn IAllocator),
        ]
    }

    pub fn get_primary(&self) -> Wp<dyn IBackendImplementation> {
        upcast!(self.primary.get(), dyn IBackendImplementation)
    }
}

/// HyperWM addition: read access to the private
/// members of `DrmBackend`, for
/// the compositor's diagnostics and the integration tests.
impl DrmBackend {
    /// `connectors`.
    pub fn connectors(&self) -> Vec<Sp<DrmConnector>> {
        self.connectors.snapshot()
    }

    /// `crtcs`.
    pub fn crtcs(&self) -> Vec<Sp<DrmCrtc>> {
        self.crtcs.snapshot()
    }

    /// `planes`.
    pub fn planes(&self) -> Vec<Sp<DrmPlane>> {
        self.planes.snapshot()
    }

    pub fn drm_props(&self) -> DrmBackendProps {
        self.drm_props.get()
    }

    /// `atomic`: whether the atomic interface is used.
    pub fn is_atomic(&self) -> bool {
        self.atomic.get()
    }

    /// `gpu`.
    pub fn gpu(&self) -> Sp<SessionDevice> {
        self.gpu.get()
    }

    pub fn renderer_required(&self) -> bool {
        self.renderer_required.get()
    }

    /// `primary`.
    pub fn primary(&self) -> Wp<DrmBackend> {
        self.primary.get()
    }

    /// `impl`.
    pub fn implementation(&self) -> Sp<dyn IDrmImplementation> {
        self.impl_.get()
    }
}

#[cfg(test)]
mod tests {
    //! The explicit device list of scanGPUs (`HYPERWM_DRM_DEVICES`), on files of
    //! this crate; tests never set the variable (it is process-wide).

    use std::cell::RefCell;

    use super::*;

    fn manifest_path(rel: &str) -> String {
        format!("{}/{}", env!("CARGO_MANIFEST_DIR"), rel)
    }

    #[test]
    fn explicit_devices_are_canonicalized_and_ordered() {
        let logs = RefCell::new(Vec::new());
        let log = |level: BackendLogLevel, msg: String| logs.borrow_mut().push((level, msg));

        let devices = vec![
            manifest_path("src/lib.rs"),
            manifest_path("Cargo.toml"),
            manifest_path("src/backend/mod.rs"),
        ];
        let missing = manifest_path("no-such-device");
        // ':' separates entries, empty entries are dropped, entries are trimmed (VarList with removeEmpty)
        let explicit = format!(
            "{}:: {} :{}",
            manifest_path("src/../Cargo.toml"),
            missing,
            manifest_path("src/backend/../lib.rs")
        );

        let order = explicit_gpu_order(&log, &explicit, &devices);
        assert_eq!(order, vec![1, 0]);

        let canonical_toml = std::fs::canonicalize(manifest_path("Cargo.toml"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let canonical_lib = std::fs::canonicalize(manifest_path("src/lib.rs"))
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let logs = logs.borrow();
        let messages: Vec<&str> = logs.iter().map(|(_, m)| m.as_str()).collect();
        assert_eq!(
            messages,
            vec![
                format!("drm: Explicit device list {}", explicit).as_str(),
                format!("drm: Failed to canonicalize path {}", missing).as_str(),
                format!("drm: Explicit device {} found", canonical_toml).as_str(),
                format!("drm: Explicit device {} not found", missing).as_str(),
                format!("drm: Explicit device {} found", canonical_lib).as_str(),
            ]
        );
        assert_eq!(logs[1].0, BackendLogLevel::Error);
        assert_eq!(logs[3].0, BackendLogLevel::Error);
    }

    #[test]
    fn an_empty_explicit_list_selects_nothing() {
        let log = |_: BackendLogLevel, _: String| {};
        assert!(explicit_gpu_order(&log, "", &[manifest_path("Cargo.toml")]).is_empty());
        assert!(explicit_gpu_order(&log, ":::", &[manifest_path("Cargo.toml")]).is_empty());
    }
}
