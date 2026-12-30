// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md section "The portal and its stream".
//
// The poll thread, the timer thread and the main thread's loop are one hypertk-core EventLoop on the portal's thread: the Wayland connection is a loop source, D-Bus calls arrive as jobs (core/dbus_bridge.rs), timers are one loop timer over the timer list, PipeWire's core registers itself on the loop.
// D-Bus is zbus (bus name BUS_NAME, `org.freedesktop.impl.portal.desktop.hyperwm`), the Wayland client is hypertk-wayland-client, the settings reader is core/portal_config.rs (the portal section of hyperde.lua, followed by its watcher on the loop).
// The dmabuf allocator is helpers' IDmabufAllocator (hyperwm-vulkan); a main device that cannot be looked up fails the allocator factory, which leaves the portal without dmabufs.
// `init` returns the process's exit code; `terminate` quits the loop and runs the embedder's hook (the binary's 5 s watchdog kills a process that does not exit).
// Globals are bound at min(advertised, generated) version, never above what the bindings know.
// A lost bus connection is noticed through zbus's message stream ending.

use std::collections::HashMap;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use hypertk_core::{EventLoop, Interest, Readiness, Registration, Source};
use hypertk_protocols::ext_image_copy_capture_v1 as ext_icc;
use hypertk_protocols::{
    linux_dmabuf_v1, wayland, wlr_foreign_toplevel_management_unstable_v1 as wlr_ftl,
    wlr_screencopy_unstable_v1 as wlr_sc, xdg_output_unstable_v1 as xdg_output,
};
use hypertk_wayland_client::{Connection, Interface};
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique, make_unique_cyclic};

use crate::core::dbus_bridge::{Bridge, Job, JobQueue};
use crate::core::portal_config::{self, ConfigSource, PortalSettings};
use crate::helpers::environment;
use crate::helpers::misc_functions::in_shell_path;
use crate::helpers::timer::Timer;
use crate::log;
use crate::portals::global_shortcuts::GlobalShortcutsPortal;
use crate::portals::input_capture::InputCapturePortal;
use crate::portals::screencopy::ScreencopyPortal;
use crate::portals::screenshot::ScreenshotPortal;
use crate::protocols::{
    ext_workspace_v1 as ext_ws, hyperwm_global_shortcuts_v1 as gs_proto,
    hyperwm_input_capture_v1 as ic_proto, hyperwm_toplevel_export_v1 as toplevel_export,
    hyperwm_toplevel_mapping_v1 as mapping_proto,
    hyperwm_workspace_image_capture_source_v1 as ws_source,
};
use crate::shared::dmabuf_allocator::{IDmabufAllocator, VulkanAllocator};
use crate::shared::session;
use crate::shared::stream_backend::{IStreamFactory, PipewireStreamFactory};
use crate::shared::toplevel_manager::ToplevelManager;
use crate::shared::toplevel_mapping_manager::ToplevelMappingManager;
use crate::shared::workspace_tracker::WorkspaceTracker;

/// The bus name the portal owns.
pub const BUS_NAME: &str = "org.freedesktop.impl.portal.desktop.hyperwm";

/// The version the binary reports.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

global!(pub static G_PORTAL_MANAGER: PortalManager);

/// A Wayland output the portal knows.
pub struct Output {
    pub name: Mut<String>,
    pub output: Sp<wayland::CcWlOutput>,
    pub xdg_output: Mut<Sp<xdg_output::CcZxdgOutputV1>>,
    pub id: Mut<u32>,
    pub refresh_rate: Mut<f32>,
    pub transform: Mut<u32>,
    pub width: Mut<u32>,
    pub height: Mut<u32>,
    pub x: Mut<i32>,
    pub y: Mut<i32>,
    pub scale: Mut<f64>,
    pub logical_x: Mut<i32>,
    pub logical_y: Mut<i32>,
    pub logical_width: Mut<i32>,
    pub logical_height: Mut<i32>,
    pub logical_position_valid: Mut<bool>,
    pub logical_size_valid: Mut<bool>,
}

impl Object for Output {}

impl Output {
    /// Creates a new instance.
    pub fn new(this: &Wp<Output>, output: Sp<wayland::CcWlOutput>) -> Self {
        let s = Output {
            name: Mut::new(String::new()),
            output,
            xdg_output: Mut::new(Sp::null()),
            id: Mut::new(0),
            refresh_rate: Mut::new(60.0),
            transform: Mut::new(0),
            width: Mut::new(0),
            height: Mut::new(0),
            x: Mut::new(0),
            y: Mut::new(0),
            scale: Mut::new(1.0),
            logical_x: Mut::new(0),
            logical_y: Mut::new(0),
            logical_width: Mut::new(0),
            logical_height: Mut::new(0),
            logical_position_valid: Mut::new(false),
            logical_size_valid: Mut::new(false),
        };

        let t = this.clone();
        s.output.set_name(move |_, name| {
            let Some(this) = t.try_pin() else { return };
            this.name.set(name.to_owned());

            log!(Log, "Found output name {}", this.name.get());
        });
        let t = this.clone();
        s.output.set_mode(move |_, _flags, width, height, refresh| {
            let Some(this) = t.try_pin() else { return };
            this.refresh_rate.set(refresh as f32);
            this.width.set(width as u32);
            this.height.set(height as u32);
        });
        let t = this.clone();
        s.output.set_geometry(
            move |_, x, y, _pw, _ph, _subpixel, _make, _model, transform| {
                let Some(this) = t.try_pin() else { return };
                this.transform.set(transform.0);
                this.x.set(x);
                this.y.set(y);
            },
        );
        let t = this.clone();
        s.output.set_scale(move |_, factor| {
            if let Some(this) = t.try_pin() {
                this.scale.set(factor as f64);
            }
        });
        s.output.set_done(|_| {
            if let Some(pm) = G_PORTAL_MANAGER.try_pin()
                && let Some(ic) = pm.portals.input_capture.try_pin()
            {
                ic.zones_changed();
            }
        });

        s
    }
}

/// A DRM format and modifier the compositor's dmabuf feedback offers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmabufModifier {
    pub fourcc: u32,
    pub modifier: u64,
}

/// The portal interfaces the manager owns.
#[derive(Default)]
pub struct Portals {
    pub screencopy: Mut<Up<ScreencopyPortal>>,
    pub screenshot: Mut<Up<ScreenshotPortal>>,
    pub global_shortcuts: Mut<Up<GlobalShortcutsPortal>>,
    pub input_capture: Mut<Up<InputCapturePortal>>,
}

/// The shared trackers the portals use.
#[derive(Default)]
pub struct Helpers {
    pub toplevel: Mut<Up<ToplevelManager>>,
    pub toplevel_mapping: Mut<Up<ToplevelMappingManager>>,
    pub workspace_tracker: Mut<Up<WorkspaceTracker>>,
}

/// The state of the compositor's dmabuf feedback.
#[derive(Clone, Debug, Default)]
pub struct DmaState {
    /// The mapped format table.
    pub format_table: Option<Vec<u8>>,
    pub device_used: bool,
    pub done: bool,
}

/// The state of the Wayland connection: the globals the portal bound.
#[derive(Default)]
pub struct WaylandConnection {
    pub display: Mut<Option<Connection>>,
    pub registry: Mut<Sp<wayland::CcWlRegistry>>,
    pub toplevel_export_mgr: Mut<Sp<toplevel_export::CcHyperwmToplevelExportManagerV1>>,
    pub icc: Mut<Sp<ext_icc::CcExtImageCopyCaptureManagerV1>>,
    pub workspace_source: Mut<Sp<ws_source::CcHyperwmWorkspaceImageCaptureSourceManagerV1>>,
    pub linux_dmabuf: Mut<Sp<linux_dmabuf_v1::CcZwpLinuxDmabufV1>>,
    pub linux_dmabuf_feedback: Mut<Sp<linux_dmabuf_v1::CcZwpLinuxDmabufFeedbackV1>>,
    pub xdg_output_manager: Mut<Sp<xdg_output::CcZxdgOutputManagerV1>>,
    pub shm: Mut<Sp<wayland::CcWlShm>>,
    /// The dmabuf allocator of the compositor's main device.
    pub gbm_device: Mut<Option<Rc<dyn IDmabufAllocator>>>,
    pub dma: Mut<DmaState>,
}

/// Makes the PipeWire side (its loop and context).
pub type StreamFactoryMaker = Box<dyn FnOnce() -> Rc<dyn IStreamFactory> + Send>;
/// Makes the allocator for a DRM device.
pub type AllocatorFactory = Box<dyn Fn(u64) -> Option<Rc<dyn IDmabufAllocator>> + Send>;

/// What the embedder can do with a running portal.
#[derive(Clone)]
pub struct PortalControl {
    terminate: hypertk_core::Sender<()>,
}

impl PortalControl {
    /// `terminate()` from another thread.
    pub fn terminate(&self) {
        let _ = self.terminate.send(());
    }
}

/// How the portal is run (the binary: everything from the environment; the
/// tests: a private bus, a socketpair to a fake compositor, fakes for
/// PipeWire and the allocator, their own variables).
pub struct PortalOptions {
    /// The bus address (`None`: the session bus).
    pub dbus_address: Option<String>,
    /// The bus name to own.
    pub bus_name: String,
    /// A connected Wayland socket (`None`: `$WAYLAND_DISPLAY`).
    pub wayland_fd: Option<OwnedFd>,
    /// The settings file in place of `hyperde.lua` in the settings
    /// directory (its modules are `FILE.d`; `None`: the default lookup).
    pub config_path: Option<PathBuf>,
    /// Variables this portal sees in place of the process's (`None`: unset).
    pub environment: HashMap<String, Option<String>>,
    /// The PipeWire side (`None`: hyperwm-pipewire-stream on PipeWire).
    pub stream_factory: Option<StreamFactoryMaker>,
    /// The allocator (`None`: hyperwm-vulkan on the compositor's device).
    pub allocator_factory: Option<AllocatorFactory>,
    /// Whether the loop takes SIGTERM and SIGINT (the binary).
    pub take_signals: bool,
    /// Gets the control handle once the portal serves.
    pub control: Option<std::sync::mpsc::Sender<PortalControl>>,
    /// Runs when the portal terminates on its own (the binary's watchdog).
    pub on_terminate: Option<Box<dyn Fn() + Send>>,
}

impl Default for PortalOptions {
    fn default() -> Self {
        PortalOptions {
            dbus_address: None,
            bus_name: BUS_NAME.to_owned(),
            wayland_fd: None,
            config_path: None,
            environment: HashMap::new(),
            stream_factory: None,
            allocator_factory: None,
            take_signals: false,
            control: None,
            on_terminate: None,
        }
    }
}

/// The portal's state: the bus connection, the Wayland connection, the
/// configuration and the timers.
pub struct PortalManager {
    pub portals: Portals,
    pub helpers: Helpers,
    pub wayland_connection: WaylandConnection,
    /// The portal's settings (the portal section of hyperde.lua).
    pub config: Mut<PortalSettings>,
    /// Where the settings come from, and their newest snapshot (`None`: the
    /// settings directories could not be resolved; the defaults apply).
    config_source: Mut<Option<ConfigSource>>,
    config_snapshot: Mut<Option<hypertk_luaconf::data::Snapshot>>,
    /// The settings watcher on the loop.
    config_watcher: Mut<Option<Rc<std::cell::RefCell<hypertk_luaconf::watch::Watcher>>>>,
    /// The format and modifier pairs the compositor offers.
    pub dmabuf_mods: Mut<Vec<DmabufModifier>>,

    terminate: Mut<bool>,
    pid: Mut<u32>,
    connection: Mut<Option<zbus::blocking::Connection>>,
    outputs: Mut<Vec<Up<Output>>>,

    event_loop: Mut<Option<EventLoop>>,
    bridge: Mut<Option<Bridge>>,
    jobs: Rc<JobQueue>,
    /// The pending timers and the loop timer that wakes for them.
    timers: Mut<Vec<Timer>>,
    timer: Mut<Option<hypertk_core::Timer>>,
    registrations: Mut<Vec<Registration>>,
    tasks: Mut<Vec<hypertk_core::Task<()>>>,
    stream_factory_maker: Mut<Option<StreamFactoryMaker>>,
    allocator_factory: Mut<Option<Rc<AllocatorFactory>>>,
    on_terminate: Mut<Option<Rc<dyn Fn()>>>,
}

impl Object for PortalManager {}

/// Runs a portal on the calling thread until it terminates; returns the
/// process's exit code.
pub fn run(mut options: PortalOptions) -> i32 {
    environment::set_overrides(std::mem::take(&mut options.environment));

    let event_loop = if options.take_signals {
        EventLoop::new()
    } else {
        EventLoop::new_without_signals()
    };
    let event_loop = match event_loop {
        Ok(event_loop) => event_loop,
        Err(e) => {
            log!(Crit, "Couldn't create the event loop ({})", e);
            return 1;
        }
    };

    let config_path = options.config_path.take();
    G_PORTAL_MANAGER.set(make_unique(PortalManager::new(config_path)));
    let code = G_PORTAL_MANAGER.pin().init(options, event_loop);
    session::clear_registries();
    G_PORTAL_MANAGER.reset();
    environment::set_overrides(HashMap::new());
    code
}

/// The Wayland connection as a loop source: flushes and dispatches before
/// every wait, reads when the socket is readable.
struct WaylandSource;

impl Source for WaylandSource {
    fn prepare(&mut self) -> bool {
        let Some(pm) = G_PORTAL_MANAGER.try_pin() else {
            return false;
        };
        let Some(display) = pm.wayland_connection.display.get() else {
            return false;
        };
        loop {
            match display.dispatch_pending() {
                Ok(0) => break,
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        let _ = display.flush();
        false
    }

    fn dispatch(&mut self, readiness: Readiness) {
        let Some(pm) = G_PORTAL_MANAGER.try_pin() else {
            return;
        };
        if readiness.contains(Readiness::HANGUP) || readiness.contains(Readiness::ERROR) {
            log!(Crit, "[core] Disconnected from pollfd id {}", 1);
            pm.terminate();
            return;
        }
        if !readiness.contains(Readiness::READABLE) {
            return;
        }
        log!(Trace, "[core] got poll event");
        let Some(display) = pm.wayland_connection.display.get() else {
            return;
        };
        let _ = display.flush();
        if display.prepare_read().is_ok() {
            if let Err(e) = display.read_events()
                && e.kind() != std::io::ErrorKind::WouldBlock
            {
                log!(Crit, "[core] Reading the Wayland socket failed ({})", e);
                pm.terminate();
                return;
            }
            let _ = display.dispatch_pending();
        } else {
            let _ = display.dispatch_pending();
        }
        if display.get_error().is_some() {
            log!(Crit, "[core] The Wayland connection failed");
            pm.terminate();
            return;
        }
        let _ = display.flush();
    }
}

impl PortalManager {
    /// Creates a new instance with the settings of hyperde.lua (`config_path`:
    /// a main file in place of the one in the settings directory).
    pub fn new(config_path: Option<PathBuf>) -> Self {
        let (config, source, snapshot) = match ConfigSource::from_environment(config_path) {
            Ok(source) => {
                let snapshot = source.evaluate(None);
                for error in snapshot.errors() {
                    log!(Warn, "[config] {}", error);
                }
                (
                    portal_config::settings(&snapshot),
                    Some(source),
                    Some(snapshot),
                )
            }
            Err(e) => {
                log!(
                    Err,
                    "[config] the settings directories: {}; the defaults apply",
                    e
                );
                (PortalSettings::default(), None, None)
            }
        };
        PortalManager {
            portals: Portals::default(),
            helpers: Helpers::default(),
            wayland_connection: WaylandConnection::default(),
            config: Mut::new(config),
            config_source: Mut::new(source),
            config_snapshot: Mut::new(snapshot),
            config_watcher: Mut::new(None),
            dmabuf_mods: Mut::new(Vec::new()),
            terminate: Mut::new(false),
            pid: Mut::new(0),
            connection: Mut::new(None),
            outputs: Mut::new(Vec::new()),
            event_loop: Mut::new(None),
            bridge: Mut::new(None),
            jobs: Rc::new(JobQueue::default()),
            timers: Mut::new(Vec::new()),
            timer: Mut::new(None),
            registrations: Mut::new(Vec::new()),
            tasks: Mut::new(Vec::new()),
            stream_factory_maker: Mut::new(None),
            allocator_factory: Mut::new(None),
            on_terminate: Mut::new(None),
        }
    }

    /// Follows hyperde.lua on the portal's loop: a change evaluates the
    /// portal section again (spec 3.7, the portal re-reads its section).
    fn watch_config(&self, event_loop: &EventLoop) {
        let set = {
            let source = self.config_source.borrow();
            let snapshot = self.config_snapshot.borrow();
            match (source.as_ref(), snapshot.as_ref()) {
                (Some(source), Some(snapshot)) => source.watch_set(snapshot),
                _ => return,
            }
        };
        let watcher = match hypertk_luaconf::watch::Watcher::new(
            &set,
            hypertk_luaconf::watch::Debounce::default(),
        ) {
            Ok(watcher) => Rc::new(std::cell::RefCell::new(watcher)),
            Err(e) => {
                log!(
                    Warn,
                    "[config] cannot follow the settings files ({}); changes apply when the portal starts again",
                    e
                );
                return;
            }
        };
        match hypertk_luaconf::watch::attach(event_loop, watcher.clone(), |_| {
            if let Some(pm) = G_PORTAL_MANAGER.try_pin() {
                pm.reload_config();
            }
        }) {
            Ok(registrations) => {
                for registration in registrations {
                    self.registrations.push(registration);
                }
                self.config_watcher.set(Some(watcher));
            }
            Err(e) => log!(Warn, "[config] cannot follow the settings files ({})", e),
        }
    }

    /// Evaluates the portal section again and takes its values.
    pub fn reload_config(&self) {
        let source = self.config_source.borrow().clone();
        let Some(source) = source else {
            return;
        };
        let previous = self.config_snapshot.take();
        let snapshot = source.evaluate(previous.as_ref());
        for error in snapshot.errors() {
            log!(Warn, "[config] {}", error);
        }
        let config = portal_config::settings(&snapshot);
        if config != *self.config.borrow() {
            log!(Log, "[config] the portal's settings changed: {:?}", config);
        }
        self.config.set(config);
        let watcher = self.config_watcher.borrow().clone();
        if let Some(watcher) = watcher
            && let Err(e) = watcher.borrow_mut().update(&source.watch_set(&snapshot))
        {
            log!(Warn, "[config] following the settings files: {}", e);
        }
        self.config_snapshot.set(Some(snapshot));
    }

    /// Binds the xdg-output of an output and keeps its logical geometry current.
    fn setup_xdg_output(&self, output: &Output, output_wp: Wp<Output>) {
        let manager = self.wayland_connection.xdg_output_manager.get();
        if !manager.valid() || output.xdg_output.get().valid() {
            return;
        }

        let Some(proxy) = manager.send_get_xdg_output(&output.output) else {
            return;
        };
        let xdg = xdg_output::CcZxdgOutputV1::new(proxy);
        output.xdg_output.set(xdg.clone());

        let o = output_wp.clone();
        xdg.set_logical_position(move |_, x, y| {
            let Some(output) = o.try_pin() else { return };
            output.logical_x.set(x);
            output.logical_y.set(y);
            output.logical_position_valid.set(true);
        });
        let o = output_wp;
        xdg.set_logical_size(move |_, width, height| {
            let Some(output) = o.try_pin() else { return };
            output.logical_width.set(width);
            output.logical_height.set(height);
            output.logical_size_valid.set(true);
        });
        xdg.set_done(|_| {
            if let Some(pm) = G_PORTAL_MANAGER.try_pin()
                && let Some(ic) = pm.portals.input_capture.try_pin()
            {
                ic.zones_changed();
            }
        });
    }

    fn bind(
        &self,
        name: u32,
        interface: &'static Interface,
        version: u32,
    ) -> Option<hypertk_wayland_client::Proxy> {
        let registry = self.wayland_connection.registry.get();
        registry.send_bind(name, interface, version.min(interface.version))
    }

    /// Handles a new Wayland global: binds the ones the portal uses.
    pub fn on_global(&self, name: u32, interface: &str, version: u32) {
        log!(Log, " | Got interface: {} (ver {})", interface, version);

        if interface == wlr_sc::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE.name
            && let Some(proxy) =
                self.bind(name, &wlr_sc::ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE, version)
        {
            let portal = ScreencopyPortal::create(wlr_sc::CcZwlrScreencopyManagerV1::new(proxy));
            self.portals.screencopy.set(portal);
        }

        if interface == gs_proto::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE.name
            && let Some(proxy) = self.bind(
                name,
                &gs_proto::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE,
                version,
            )
        {
            let portal = GlobalShortcutsPortal::create(
                gs_proto::CcHyperwmGlobalShortcutsManagerV1::new(proxy),
            );
            self.portals.global_shortcuts.set(portal);
        }
        if interface == ic_proto::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE.name {
            if let Some(proxy) = self.bind(
                name,
                &ic_proto::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
                version,
            ) {
                let portal = InputCapturePortal::create(
                    ic_proto::CcHyperwmInputCaptureManagerV1::new(proxy),
                );
                self.portals.input_capture.set(portal);
            }
        } else if interface == xdg_output::ZXDG_OUTPUT_MANAGER_V1_INTERFACE.name {
            if let Some(proxy) = self.bind(
                name,
                &xdg_output::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
                version.min(3),
            ) {
                self.wayland_connection
                    .xdg_output_manager
                    .set(xdg_output::CcZxdgOutputManagerV1::new(proxy));
            }

            for output in self.outputs_snapshot() {
                if let Some(o) = output.try_pin() {
                    self.setup_xdg_output(&o, output.clone());
                }
            }
        } else if interface == toplevel_export::HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE.name {
            if let Some(proxy) = self.bind(
                name,
                &toplevel_export::HYPERWM_TOPLEVEL_EXPORT_MANAGER_V1_INTERFACE,
                version,
            ) {
                self.wayland_connection.toplevel_export_mgr.set(
                    toplevel_export::CcHyperwmToplevelExportManagerV1::new(proxy),
                );
            }
        } else if interface == wayland::WL_OUTPUT_INTERFACE.name {
            let Some(proxy) = self.bind(name, &wayland::WL_OUTPUT_INTERFACE, version) else {
                return;
            };
            let output =
                make_unique_cyclic(|this| Output::new(this, wayland::CcWlOutput::new(proxy)));
            output.id.set(name);
            let weak = output.downgrade();
            self.outputs.push(output);
            if let Some(o) = weak.try_pin() {
                self.setup_xdg_output(&o, weak.clone());
            }
        } else if interface == linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE.name {
            if version < 4 {
                log!(Err, "cannot use linux_dmabuf with ver < 4");
                return;
            }

            let Some(proxy) = self.bind(
                name,
                &linux_dmabuf_v1::ZWP_LINUX_DMABUF_V1_INTERFACE,
                version,
            ) else {
                return;
            };
            let dmabuf = linux_dmabuf_v1::CcZwpLinuxDmabufV1::new(proxy);
            self.wayland_connection.linux_dmabuf.set(dmabuf.clone());
            let Some(feedback_proxy) = dmabuf.send_get_default_feedback() else {
                return;
            };
            let feedback = linux_dmabuf_v1::CcZwpLinuxDmabufFeedbackV1::new(feedback_proxy);
            self.wayland_connection
                .linux_dmabuf_feedback
                .set(feedback.clone());
            self.setup_dmabuf_feedback(&feedback);
        } else if interface == wayland::WL_SHM_INTERFACE.name {
            if let Some(proxy) = self.bind(name, &wayland::WL_SHM_INTERFACE, version) {
                self.wayland_connection
                    .shm
                    .set(wayland::CcWlShm::new(proxy));
            }
        } else if interface == wlr_ftl::ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE.name {
            self.helpers
                .toplevel
                .set(make_unique(ToplevelManager::new(name, version)));

            // The toplevels are watched from the start unless the configuration asks for dynamic binding.
            if !self.config.borrow().toplevel_dynamic_bind {
                self.helpers.toplevel.pin().activate();
            }
        } else if interface == mapping_proto::HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE.name {
            if let Some(proxy) = self.bind(
                name,
                &mapping_proto::HYPERWM_TOPLEVEL_MAPPING_MANAGER_V1_INTERFACE,
                version,
            ) {
                self.helpers
                    .toplevel_mapping
                    .set(make_unique(ToplevelMappingManager::new(
                        mapping_proto::CcHyperwmToplevelMappingManagerV1::new(proxy),
                    )));
            }
        } else if interface == ext_ws::EXT_WORKSPACE_MANAGER_V1_INTERFACE.name {
            if let Some(proxy) = self.bind(name, &ext_ws::EXT_WORKSPACE_MANAGER_V1_INTERFACE, 1) {
                let manager = ext_ws::CcExtWorkspaceManagerV1::new(proxy);
                self.helpers
                    .workspace_tracker
                    .set(make_unique_cyclic(|this| {
                        WorkspaceTracker::new(this, manager)
                    }));
            }
        } else if interface == ext_icc::EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE.name {
            if let Some(proxy) = self.bind(
                name,
                &ext_icc::EXT_IMAGE_COPY_CAPTURE_MANAGER_V1_INTERFACE,
                1,
            ) {
                self.wayland_connection
                    .icc
                    .set(ext_icc::CcExtImageCopyCaptureManagerV1::new(proxy));
            }
        } else if interface
            == ws_source::HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE.name
            && let Some(proxy) = self.bind(
                name,
                &ws_source::HYPERWM_WORKSPACE_IMAGE_CAPTURE_SOURCE_MANAGER_V1_INTERFACE,
                1,
            )
        {
            self.wayland_connection
                .workspace_source
                .set(ws_source::CcHyperwmWorkspaceImageCaptureSourceManagerV1::new(proxy));
        }
    }

    fn setup_dmabuf_feedback(&self, feedback: &linux_dmabuf_v1::CcZwpLinuxDmabufFeedbackV1) {
        feedback.set_main_device(|_, device_arr| {
            log!(Log, "[core] dmabufFeedbackMainDevice");

            let pm = G_PORTAL_MANAGER.pin();
            if pm.wayland_connection.dma.borrow().done {
                return;
            }

            assert_eq!(device_arr.len(), 8);
            let device = u64::from_ne_bytes(device_arr.try_into().expect("8 bytes"));

            let allocator = pm.create_gbm_device(device);
            pm.wayland_connection.gbm_device.set(allocator);
        });
        feedback.set_format_table(|_, fd, size| {
            log!(Trace, "[core] dmabufFeedbackFormatTable");

            let pm = G_PORTAL_MANAGER.pin();
            if pm.wayland_connection.dma.borrow().done {
                return;
            }

            pm.dmabuf_mods.clear();

            match map_format_table(&fd, size as usize) {
                Some(table) => pm.wayland_connection.dma.borrow_mut().format_table = Some(table),
                None => {
                    log!(Err, "[core] format table failed to mmap");
                    pm.wayland_connection.dma.borrow_mut().format_table = None;
                }
            }
        });
        feedback.set_done(|_| {
            log!(Trace, "[core] dmabufFeedbackDone");

            let pm = G_PORTAL_MANAGER.pin();
            let mut dma = pm.wayland_connection.dma.borrow_mut();
            if dma.done {
                return;
            }

            dma.format_table = None;
            dma.done = true;
        });
        feedback.set_tranche_target_device(|_, device_arr| {
            log!(Trace, "[core] dmabufFeedbackTrancheTargetDevice");

            let pm = G_PORTAL_MANAGER.pin();
            if pm.wayland_connection.dma.borrow().done {
                return;
            }

            assert_eq!(device_arr.len(), 8);
            let device = u64::from_ne_bytes(device_arr.try_into().expect("8 bytes"));

            if let Some(gbm) = pm.wayland_connection.gbm_device.get() {
                let used = gbm.device_matches(device);
                pm.wayland_connection.dma.borrow_mut().device_used = used;
            } else {
                let allocator = pm.create_gbm_device(device);
                pm.wayland_connection.gbm_device.set(allocator);
                pm.wayland_connection.dma.borrow_mut().device_used = false;
            }
        });
        feedback.set_tranche_formats(|_, indices| {
            log!(Trace, "[core] dmabufFeedbackTrancheFormats");

            let pm = G_PORTAL_MANAGER.pin();
            let entries: Vec<DmabufModifier> = {
                let dma = pm.wayland_connection.dma.borrow();
                if dma.done {
                    return;
                }

                let Some(table) = dma.format_table.as_ref() else {
                    return;
                };
                if !dma.device_used {
                    return;
                }

                // An entry in the table has to be 16 bytes long
                let n_modifiers = table.len() / 16;
                indices
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_ne_bytes(*c) as usize)
                    .filter(|&idx| idx < n_modifiers)
                    .map(|idx| {
                        let entry = &table[idx * 16..idx * 16 + 16];
                        DmabufModifier {
                            fourcc: u32::from_ne_bytes(entry[0..4].try_into().expect("4 bytes")),
                            modifier: u64::from_ne_bytes(entry[8..16].try_into().expect("8 bytes")),
                        }
                    })
                    .collect()
            };
            for entry in entries {
                pm.dmabuf_mods.push(entry);
            }
        });
        feedback.set_tranche_done(|_| {
            log!(Trace, "[core] dmabufFeedbackTrancheDone");

            let pm = G_PORTAL_MANAGER.pin();
            let mut dma = pm.wayland_connection.dma.borrow_mut();
            if dma.done {
                return;
            }

            dma.device_used = false;
        });
    }

    /// Handles the removal of a Wayland global.
    pub fn on_global_removed(&self, name: u32) {
        self.outputs.erase_if(|other| other.id.get() == name);
    }

    /// Runs the portal: connects to the bus and to Wayland, then serves until
    /// it terminates. Returns the process's exit code.
    fn init(&self, options: PortalOptions, event_loop: EventLoop) -> i32 {
        self.pid.set(std::process::id());

        let PortalOptions {
            dbus_address,
            bus_name,
            wayland_fd,
            stream_factory,
            allocator_factory,
            control,
            on_terminate,
            ..
        } = options;
        self.event_loop.set(Some(event_loop.clone()));
        self.watch_config(&event_loop);
        self.stream_factory_maker.set(stream_factory);
        self.allocator_factory.set(allocator_factory.map(Rc::new));
        self.on_terminate.set(on_terminate.map(|f| -> Rc<dyn Fn()> {
            let f: Box<dyn Fn()> = f;
            Rc::from(f)
        }));

        // The jobs the D-Bus interfaces send (they need the bridge before any
        // portal registers its interface).
        let jobs = self.jobs.clone();
        let (sender, registration) = match event_loop.channel(move |job: Job| jobs.push(job)) {
            Ok(pair) => pair,
            Err(e) => {
                log!(Crit, "Couldn't create the job channel ({})", e);
                return 1;
            }
        };
        self.registrations.push(registration);
        self.bridge.set(Some(Bridge::new(sender)));

        let builder = match dbus_address.as_deref() {
            Some(address) => zbus::blocking::connection::Builder::address(address),
            None => zbus::blocking::connection::Builder::session(),
        };
        let connection = builder
            .and_then(|b| b.name(bus_name.as_str()))
            .and_then(|b| b.build());
        match connection {
            Ok(conn) => self.connection.set(Some(conn)),
            Err(e) => {
                log!(Crit, "Couldn't create the dbus connection ({})", e);
                return 1;
            }
        }

        // init wayland connection
        let display = match wayland_fd {
            Some(fd) => Connection::connect_to_fd(fd),
            None => Connection::connect(None),
        };
        let display = match display {
            Ok(display) => display,
            Err(_) => {
                log!(Crit, "Couldn't connect to a wayland compositor");
                return 1;
            }
        };
        self.wayland_connection.display.set(Some(display.clone()));

        if let Some(env) = environment::get_env("XDG_CURRENT_DESKTOP") {
            log!(Log, "XDG_CURRENT_DESKTOP set to {}", env);

            if env != "HyperWM" && env != "HyperDE" {
                log!(
                    Warn,
                    "Not running on HyperWM or HyperDE, some features might be unavailable"
                );
            }
        } else {
            log!(
                Warn,
                "XDG_CURRENT_DESKTOP unset, running on an unknown desktop"
            );
        }

        let wl_display = wayland::CcWlDisplay::new(display.display().create_wrapper());
        let Some(registry_proxy) = wl_display.send_get_registry() else {
            log!(Crit, "Couldn't connect to a wayland compositor");
            return 1;
        };
        let registry = wayland::CcWlRegistry::new(registry_proxy);
        registry.set_global(|_, name, iface, ver| {
            G_PORTAL_MANAGER.pin().on_global(name, iface, ver);
        });
        registry.set_global_remove(|_, name| {
            G_PORTAL_MANAGER.pin().on_global_removed(name);
        });
        self.wayland_connection.registry.set(registry);

        log!(Log, "Gathering exported interfaces");

        self.roundtrip();
        // A second roundtrip lets per-output protocol objects created from registry
        // globals, such as xdg_output, receive their initial state.
        self.roundtrip();

        match self.portals.screencopy.try_pin() {
            None => log!(
                Warn,
                "Screencopy not started: compositor doesn't support zwlr_screencopy_v1 or pw refused a loop"
            ),
            Some(screencopy) => {
                let toplevel = self.wayland_connection.toplevel_export_mgr.get();
                if toplevel.valid() {
                    screencopy.append_toplevel_export(toplevel);
                }
                let icc = self.wayland_connection.icc.get();
                if icc.valid() {
                    screencopy.append_icc(icc);
                }
                let workspace_source = self.wayland_connection.workspace_source.get();
                if workspace_source.valid() {
                    screencopy.append_workspace_source(workspace_source);
                }
            }
        }

        if !in_shell_path("grim") {
            log!(Warn, "grim not found. Screenshots will not work.");
        } else {
            self.portals.screenshot.set(ScreenshotPortal::create());

            if !in_shell_path("slurp") {
                log!(
                    Warn,
                    "slurp not found. You won't be able to select a region when screenshotting."
                );
            }

            if !in_shell_path("slurp") && !in_shell_path("hyperwm-picker") {
                log!(
                    Warn,
                    "Neither slurp nor hyperwm-picker found. You won't be able to pick colors."
                );
            } else if !in_shell_path("hyperwm-picker") {
                log!(
                    Info,
                    "hyperwm-picker not found. We suggest to use hyperwm-picker for color picking to be less meh."
                );
            }
        }

        self.roundtrip();

        self.start_event_loop(event_loop, control);
        0
    }

    fn start_event_loop(
        &self,
        event_loop: EventLoop,
        control: Option<std::sync::mpsc::Sender<PortalControl>>,
    ) {
        let Some(display) = self.wayland_connection.display.get() else {
            return;
        };
        match event_loop.add_source(display.get_fd(), Interest::READABLE, WaylandSource) {
            Ok(registration) => self.registrations.push(registration),
            Err(e) => {
                log!(Crit, "[core] Polling fds failed with {}", e);
                return;
            }
        }

        // The jobs run one after another.
        let jobs = self.jobs.clone();
        self.tasks.push(event_loop.spawn_local(jobs.run()));

        let (terminate_tx, registration) = match event_loop.channel(|(): ()| {
            if let Some(pm) = G_PORTAL_MANAGER.try_pin() {
                pm.terminate();
            }
        }) {
            Ok(pair) => pair,
            Err(e) => {
                log!(Crit, "[core] Couldn't create the control channel ({})", e);
                return;
            }
        };
        self.registrations.push(registration);

        // The bus: its message stream ends when the connection does.
        if let Some(conn) = self.get_connection() {
            let terminate = terminate_tx.clone();
            let _ = std::thread::Builder::new()
                .name("portal-bus-watch".into())
                .spawn(move || watch_bus(conn, terminate));
        }

        if let Some(control) = control {
            let _ = control.send(PortalControl {
                terminate: terminate_tx,
            });
        }

        if !self.terminate.get()
            && let Err(e) = event_loop.run()
        {
            log!(Crit, "[core] Polling fds failed with {}", e);
        }

        log!(Err, "[core] Terminated");

        self.jobs.clear();
        self.tasks.clear();
        self.portals.global_shortcuts.reset();
        self.portals.screencopy.reset();
        self.portals.screenshot.reset();
        self.helpers.toplevel.reset();
        self.helpers.toplevel_mapping.reset();
        self.portals.input_capture.reset();
        self.helpers.workspace_tracker.reset();

        self.connection.set(None);
        self.release_wayland();

        self.timers.clear();
        self.timer.set(None);
        self.registrations.clear();
        self.bridge.set(None);
        self.event_loop.set(None);
    }

    /// The D-Bus connection, once it is up.
    pub fn get_connection(&self) -> Option<zbus::blocking::Connection> {
        self.connection.get()
    }

    /// The bridge the D-Bus interfaces send their calls through.
    pub fn bridge(&self) -> Bridge {
        self.bridge.get().expect("the portal's job channel exists")
    }

    /// The output with that name.
    pub fn get_output_from_name(&self, name: &str) -> Option<Wp<Output>> {
        self.outputs_snapshot()
            .into_iter()
            .find(|o| o.try_pin().is_some_and(|o| o.name.get() == name))
    }

    fn outputs_snapshot(&self) -> Vec<Wp<Output>> {
        self.outputs
            .borrow()
            .iter()
            .map(|o| o.downgrade())
            .collect()
    }

    /// All outputs.
    pub fn get_all_outputs(&self) -> Vec<hyperwm_utils::memory::Pinned<Output>> {
        self.outputs_snapshot()
            .into_iter()
            .filter_map(|o| o.try_pin())
            .collect()
    }

    /// Creates the dmabuf allocator for the DRM device `dev`.
    pub fn create_gbm_device(&self, dev: u64) -> Option<Rc<dyn IDmabufAllocator>> {
        match self.allocator_factory.get() {
            Some(factory) => factory(dev),
            None => VulkanAllocator::for_dev_t(dev).map(|a| Rc::new(a) as Rc<dyn IDmabufAllocator>),
        }
    }

    /// The PipeWire side, made once (`pw_loop_new` and `pw_context_new`).
    pub fn create_stream_factory(&self) -> Rc<dyn IStreamFactory> {
        match self.stream_factory_maker.take() {
            Some(maker) => maker(),
            None => Rc::new(PipewireStreamFactory::connect()),
        }
    }

    /// Adds a timer to the loop.
    pub fn add_timer(&self, timer: Timer) {
        log!(Trace, "[core] adding timer for {}ms", timer.duration());
        self.timers.push(timer);
        self.rearm_timers();
    }

    fn rearm_timers(&self) {
        let nearest = self.timers.borrow().iter().map(Timer::deadline).min();
        let Some(nearest) = nearest else {
            return;
        };
        if self.timer.borrow().is_none() {
            let Some(event_loop) = self.event_loop.get() else {
                return;
            };
            match hypertk_core::Timer::new(&event_loop, || {
                if let Some(pm) = G_PORTAL_MANAGER.try_pin() {
                    pm.on_timers();
                }
            }) {
                Ok(timer) => self.timer.set(Some(timer)),
                Err(e) => {
                    log!(Err, "[core] Couldn't create a timer ({})", e);
                    return;
                }
            }
        }
        if let Some(timer) = self.timer.borrow().as_ref() {
            timer.start_at(nearest + Duration::from_micros(100));
        }
    }

    /// The timer part of the main loop's iteration.
    fn on_timers(&self) {
        let to_remove: Vec<Timer> = self
            .timers
            .borrow()
            .iter()
            .filter(|t| t.passed())
            .cloned()
            .collect();
        // Callbacks may add timers and reallocate the owning vector.
        for timer in &to_remove {
            log!(
                Trace,
                "[core] calling timer {:x}",
                Rc::as_ptr(&timer.callback) as *const () as usize
            );
            (timer.callback)();
        }

        if !to_remove.is_empty() {
            self.timers.erase_if(|t| {
                to_remove
                    .iter()
                    .any(|other| Rc::ptr_eq(&other.callback, &t.callback))
            });
        }
        self.rearm_timers();
    }

    /// Waits until the compositor has answered every request sent so far.
    pub fn roundtrip(&self) -> bool {
        let Some(display) = self.wayland_connection.display.get() else {
            return false;
        };
        display.roundtrip().is_ok()
    }

    /// Dispatches the pending Wayland events.
    pub fn dispatch(&self) -> bool {
        let Some(display) = self.wayland_connection.display.get() else {
            return false;
        };
        display.dispatch().is_ok()
    }

    /// Releases the Wayland connection state.
    pub fn release_wayland(&self) {
        self.outputs.clear();
        self.wayland_connection.linux_dmabuf_feedback.reset();
        self.wayland_connection.linux_dmabuf.reset();
        self.wayland_connection.toplevel_export_mgr.reset();
        self.wayland_connection.xdg_output_manager.reset();
        self.wayland_connection.shm.reset();
        self.wayland_connection.icc.reset();
        self.wayland_connection.workspace_source.reset();
        self.wayland_connection.registry.reset();
        self.wayland_connection.gbm_device.set(None);

        let Some(display) = self.wayland_connection.display.take() else {
            return;
        };

        display.disconnect();
    }

    /// Quits the loop and runs the embedder's hook.
    pub fn terminate(&self) {
        self.terminate.set(true);

        // if we don't exit in 5s, we'll kill by force: the embedder's hook
        // (the binary starts its watchdog there).
        if let Some(hook) = self.on_terminate.get() {
            hook();
        }

        if let Some(event_loop) = self.event_loop.get() {
            event_loop.quit(0);
        }
    }

    /// Whether `terminate()` was called.
    pub fn terminating(&self) -> bool {
        self.terminate.get()
    }

    /// The portal thread's loop.
    pub fn event_loop(&self) -> Option<EventLoop> {
        self.event_loop.get()
    }
}

/// Reads a dmabuf feedback format table (`mmap(size, PROT_READ, MAP_PRIVATE)`).
fn map_format_table(fd: &OwnedFd, size: usize) -> Option<Vec<u8>> {
    if size == 0 {
        return Some(Vec::new());
    }
    // SAFETY: a fresh private read-only mapping of `size` bytes of `fd`;
    // it is copied and unmapped before anything else can touch it.
    unsafe {
        let ptr = rustix::mm::mmap(
            std::ptr::null_mut(),
            size,
            rustix::mm::ProtFlags::READ,
            rustix::mm::MapFlags::PRIVATE,
            fd.as_fd(),
            0,
        )
        .ok()?;
        let copy = std::slice::from_raw_parts(ptr as *const u8, size).to_vec();
        let _ = rustix::mm::munmap(ptr, size);
        Some(copy)
    }
}

/// Waits for the bus connection to end, then asks the portal's thread to
/// terminate. Runs on its own thread with
/// zbus's blocking iterator over a rare signal; the iterator ends with the
/// connection.
fn watch_bus(conn: zbus::blocking::Connection, terminate: hypertk_core::Sender<()>) {
    let rule = zbus::MatchRule::builder()
        .msg_type(zbus::message::Type::Signal)
        .sender("org.freedesktop.DBus")
        .and_then(|b| b.interface("org.freedesktop.DBus"))
        .and_then(|b| b.member("NameLost"))
        .map(|b| b.build());
    let Ok(rule) = rule else { return };
    let Ok(iterator) = zbus::blocking::MessageIterator::for_match_rule(rule, &conn, None) else {
        return;
    };
    drop(conn);
    for item in iterator {
        if item.is_err() {
            break;
        }
    }
    // After the portal's own teardown nobody listens any more.
    if terminate.send(()).is_ok() {
        log!(Crit, "[core] Disconnected from pollfd id {}", 0);
    }
}
