// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - Every resource class is built with `make_shared_cyclic` because its handlers capture the object; `self_` holds that `Wp`.
// - `destroy_resource_manager`, `_head`, `_mode`, `_configuration` and `_configuration_head` remove one kind of resource each.
// - The listener on the monitor rule manager's `state_reloaded` signal is a member (`state_reloaded`): a static would outlive the protocol; it captures the protocol's own `Wp`.
// - The committed properties are the `OUTPUT_HEAD_COMMITTED_*` constants on `u32`, combined in `committed_properties`.
// - The transform and adaptive sync arguments arrive as the generated newtypes (`WlOutputTransform` and so on), whose raw values the range checks read.
// - `head_from_resource` and `mode_from_resource` compare `Resource` handles.

use std::collections::HashMap;

use hyperwm_backend::output::output::OutputMode;
use hyperwm_protocols::wayland;
use hyperwm_protocols::wlr_output_management_unstable_v1 as wlr;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Fixed, Interface, Resource};

use crate::compositor::G_COMPOSITOR;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::log;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The output head committed mode constant.
pub const OUTPUT_HEAD_COMMITTED_MODE: u32 = 1 << 0;
/// The output head committed custom mode constant.
pub const OUTPUT_HEAD_COMMITTED_CUSTOM_MODE: u32 = 1 << 1;
/// The output head committed position constant.
pub const OUTPUT_HEAD_COMMITTED_POSITION: u32 = 1 << 2;
/// The output head committed transform constant.
pub const OUTPUT_HEAD_COMMITTED_TRANSFORM: u32 = 1 << 3;
/// The output head committed scale constant.
pub const OUTPUT_HEAD_COMMITTED_SCALE: u32 = 1 << 4;
/// The output head committed adaptive sync constant.
pub const OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC: u32 = 1 << 5;

/// The wlr manager custom mode.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WlrManagerCustomMode {
    pub size: Vector2D,
    pub refresh: u32,
}

/// The wlr manager output state.
#[derive(Clone, Debug)]
pub struct WlrManagerOutputState {
    pub committed_properties: u32,

    pub mode: Wp<OutputModeResource>,
    pub custom_mode: WlrManagerCustomMode,
    pub position: Vector2D,
    pub transform: wayland::WlOutputTransform,
    pub scale: f32,
    pub adaptive_sync: bool,
    pub enabled: bool,
}

impl Default for WlrManagerOutputState {
    fn default() -> Self {
        WlrManagerOutputState {
            committed_properties: 0,
            mode: Wp::null(),
            custom_mode: WlrManagerCustomMode::default(),
            position: Vector2D::default(),
            transform: wayland::WlOutputTransform::NORMAL,
            scale: 1.0,
            adaptive_sync: false,
            enabled: true,
        }
    }
}

/// The output state a wlr-output-management client set for a monitor.
#[derive(Clone, Debug, PartialEq)]
pub struct WlrManagerSavedOutputState {
    pub committed_properties: u32,
    pub resolution: Vector2D,
    pub refresh: u32,
    pub position: Vector2D,
    pub transform: wayland::WlOutputTransform,
    pub scale: f32,
    pub adaptive_sync: bool,
    pub enabled: bool,
}

impl Default for WlrManagerSavedOutputState {
    fn default() -> Self {
        WlrManagerSavedOutputState {
            committed_properties: 0,
            resolution: Vector2D::default(),
            refresh: 0,
            position: Vector2D::default(),
            transform: wayland::WlOutputTransform::NORMAL,
            scale: 1.0,
            adaptive_sync: false,
            enabled: true,
        }
    }
}

impl Object for WlrManagerSavedOutputState {}
hyperwm_utils::impl_castable!(WlrManagerSavedOutputState);

/// The output manager.
pub struct OutputManager {
    /// holds the states for this manager.
    pub monitor_states: Mut<HashMap<String, WlrManagerSavedOutputState>>,

    pub(crate) resource: Sp<wlr::ZwlrOutputManagerV1>,
    pub(crate) stopped: Mut<bool>,
    pub(crate) self_: Mut<Wp<OutputManager>>,
    pub(crate) heads: Mut<Vec<Wp<OutputHead>>>,
}

impl Object for OutputManager {}
hyperwm_utils::impl_castable!(OutputManager);

impl OutputManager {
    /// Creates the output manager; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(this: &Wp<OutputManager>, resource: Sp<wlr::ZwlrOutputManagerV1>) -> OutputManager {
        let s = OutputManager {
            monitor_states: Mut::new(HashMap::new()),
            resource,
            stopped: Mut::new(false),
            self_: Mut::new(Wp::null()),
            heads: Mut::new(Vec::new()),
        };

        if !s.good() {
            return s;
        }

        log!(Debug, "New OutputManager registered");

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT
                    .pin()
                    .destroy_resource_manager(&this);
            }
        });

        let t = this.clone();
        s.resource.set_stop(move |_r| {
            t.pin().stopped.set(true);
        });

        let t = this.clone();
        s.resource.set_create_configuration(move |_r, id, _serial| {
            let this = t.pin();
            log!(Debug, "Creating new configuration");

            let owner = this.self_.lock();
            let resource = make_shared_cyclic(|c| {
                OutputConfiguration::new(
                    c,
                    wlr::ZwlrOutputConfigurationV1::new(
                        &this.resource.client(),
                        this.resource.version(),
                        id,
                    ),
                    owner.clone(),
                )
            });
            let proto = PROTO_OUTPUT_MANAGEMENT.pin();
            proto.configurations.push(resource.clone());

            if !resource.good() {
                this.resource.no_memory();
                let removed = proto.configurations.pop();
                drop(removed);
                return;
            }

            resource.self_.set(resource.downgrade());
        });

        // send all heads at start
        for m in monitor_state().all_monitors() {
            log!(Debug, " | sending output head for {}", m.name.get());

            s.make_and_send_new_head(m);
        }

        s.send_done();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Builds the and send new head.
    fn make_and_send_new_head(&self, p_monitor: MonitorSp) {
        if self.stopped.get() {
            return;
        }

        let resource = make_shared_cyclic(|h| {
            OutputHead::new(
                h,
                wlr::ZwlrOutputHeadV1::new(&self.resource.client(), self.resource.version(), 0),
                p_monitor.clone(),
            )
        });
        let proto = PROTO_OUTPUT_MANAGEMENT.pin();
        proto.heads.push(resource.clone());

        if !resource.good() {
            self.resource.no_memory();
            let removed = proto.heads.pop();
            drop(removed);
            return;
        }
        drop(proto);

        self.heads.push(resource.downgrade());

        self.resource.send_head(&resource.resource);
        resource.send_all_data();
    }

    /// Ensures the monitor sent.
    pub fn ensure_monitor_sent(&self, p_monitor: MonitorSp) {
        for hw in self.heads.snapshot() {
            let h = hw.lock();

            if !h.valid() {
                continue;
            }

            if h.monitor.get() == p_monitor {
                return;
            }
        }

        self.make_and_send_new_head(p_monitor);

        self.send_done();
    }

    /// Sends the done event.
    pub fn send_done(&self) {
        self.resource
            .send_done(G_COMPOSITOR.pin().display().next_serial());
    }
}

/// The output mode resource.
pub struct OutputModeResource {
    pub(crate) resource: Sp<wlr::ZwlrOutputModeV1>,
    pub(crate) mode: Wp<OutputMode>,
}

impl Object for OutputModeResource {}
hyperwm_utils::impl_castable!(OutputModeResource);

impl OutputModeResource {
    /// Creates the mode resource for an output mode; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<OutputModeResource>,
        resource: Sp<wlr::ZwlrOutputModeV1>,
        mode: Sp<OutputMode>,
    ) -> OutputModeResource {
        let s = OutputModeResource {
            resource,
            mode: mode.downgrade(),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_release(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT.pin().destroy_resource_mode(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT.pin().destroy_resource_mode(&this);
            }
        });

        s
    }

    /// Sends the all data event.
    pub fn send_all_data(&self) {
        let Some(mode) = self.mode.try_pin() else {
            return;
        };

        log!(
            Debug,
            "  | sending mode {}x{}@{}mHz, pref: {}",
            mode.pixel_size.x,
            mode.pixel_size.y,
            mode.refresh_rate,
            mode.preferred
        );

        self.resource
            .send_size(mode.pixel_size.x as i32, mode.pixel_size.y as i32);
        if mode.refresh_rate > 0 {
            self.resource.send_refresh(mode.refresh_rate as i32);
        }
        if mode.preferred {
            self.resource.send_preferred();
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the mode.
    pub fn get_mode(&self) -> Sp<OutputMode> {
        self.mode.lock()
    }
}

/// The signal listeners of the output head.
#[derive(Default)]
pub struct OutputHeadListeners {
    pub monitor_destroy: ListenerHandle,
    pub monitor_mode_change: ListenerHandle,
}

/// The output head.
pub struct OutputHead {
    pub(crate) resource: Sp<wlr::ZwlrOutputHeadV1>,
    pub(crate) monitor: Mut<MonitorWp>,
    pub(crate) modes: Mut<Vec<Wp<OutputModeResource>>>,
    pub(crate) listeners: Mut<OutputHeadListeners>,
}

impl Object for OutputHead {}
hyperwm_utils::impl_castable!(OutputHead);

impl OutputHead {
    /// Creates the output head; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<OutputHead>,
        resource: Sp<wlr::ZwlrOutputHeadV1>,
        p_monitor: MonitorSp,
    ) -> OutputHead {
        let s = OutputHead {
            resource,
            monitor: Mut::new(p_monitor.downgrade()),
            modes: Mut::new(Vec::new()),
            listeners: Mut::new(OutputHeadListeners::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_release(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT.pin().destroy_resource_head(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT.pin().destroy_resource_head(&this);
            }
        });

        let t = this.clone();
        let monitor_destroy = crate::event::event_bus::bus()
            .events
            .monitor
            .destroy_mon
            .listen(move |m| {
                let this = t.pin();
                if *m != this.monitor.get() {
                    return;
                }

                this.resource.send_finished();

                for mw in this.modes.snapshot() {
                    let m = mw.lock();

                    if !m.valid() {
                        continue;
                    }

                    m.resource.send_finished();
                }

                this.monitor.reset();
                for m in PROTO_OUTPUT_MANAGEMENT.pin().managers.snapshot() {
                    m.send_done();
                }
            });

        let t = this.clone();
        let monitor_mode_change = p_monitor.events.mode_changed.listen(move |_| {
            t.pin().update_mode();
        });

        {
            let mut listeners = s.listeners.borrow_mut();
            listeners.monitor_destroy = monitor_destroy;
            listeners.monitor_mode_change = monitor_mode_change;
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends all data of the head; this has to be separate as the head is sent first, then the data is set.
    pub fn send_all_data(&self) {
        let version = self.resource.version();
        let monitor = self.monitor.get().pin();
        let output = monitor.output.get();
        let output_base = output.output_base();

        self.resource.send_name(&monitor.name.get());
        self.resource.send_description(&monitor.description.get());
        let physical_size = output_base.physical_size.get();
        if physical_size.x > 0.0 && physical_size.y > 0.0 {
            self.resource
                .send_physical_size(physical_size.x as i32, physical_size.y as i32);
        }
        self.resource.send_enabled(monitor.enabled.get() as i32);

        if monitor.enabled.get() {
            let position = monitor.position.get();
            self.resource
                .send_position(position.x as i32, position.y as i32);
            self.resource.send_transform(monitor.transform.get());
            self.resource
                .send_scale(Fixed::from_f64(monitor.scale.get() as f64));
        }

        let make = output_base.make.get();
        if !make.is_empty() && version >= 2 {
            self.resource.send_make(&make);
        }
        let model = output_base.model.get();
        if !model.is_empty() && version >= 2 {
            self.resource.send_model(&model);
        }
        let serial = output_base.serial.get();
        if !serial.is_empty() && version >= 2 {
            self.resource.send_serial_number(&serial);
        }

        if version >= 4 {
            self.resource
                .send_adaptive_sync(if monitor.vrr_active.get() {
                    wlr::ZwlrOutputHeadV1AdaptiveSyncState::ENABLED
                } else {
                    wlr::ZwlrOutputHeadV1AdaptiveSyncState::DISABLED
                });
        }

        // send all available modes

        if self.modes.is_empty() {
            let modes = output_base.modes.get();
            let custom_mode = output_base.state.state().custom_mode;
            if !modes.is_empty() {
                for m in modes {
                    self.make_and_send_new_mode(m);
                }
            } else if custom_mode.valid() {
                self.make_and_send_new_mode(custom_mode);
            } else {
                self.make_and_send_new_mode(Sp::null());
            }
        }

        // send current mode
        if monitor.enabled.get() {
            let state_mode = output_base.state.state().mode;
            for mw in self.modes.snapshot() {
                let m = mw.lock();

                if !m.valid() {
                    continue;
                }

                if m.mode == state_mode {
                    if let Some(mode) = m.mode.try_pin() {
                        log!(
                            Debug,
                            "  | sending current mode for {}: {}x{}@{}",
                            monitor.name.get(),
                            mode.pixel_size.x,
                            mode.pixel_size.y,
                            mode.refresh_rate
                        );
                    } else {
                        log!(
                            Debug,
                            "  | sending current mode for {}: null (fake)",
                            monitor.name.get()
                        );
                    }
                    self.resource.send_current_mode(&m.resource);
                    break;
                }
            }
        }
    }

    /// Updates the mode.
    pub fn update_mode(&self) {
        let monitor = self.monitor.get().pin();
        self.resource.send_enabled(monitor.enabled.get() as i32);

        if monitor.enabled.get() {
            let position = monitor.position.get();
            self.resource
                .send_position(position.x as i32, position.y as i32);
            self.resource.send_transform(monitor.transform.get());
            self.resource
                .send_scale(Fixed::from_f64(monitor.scale.get() as f64));
        }

        if self.resource.version() >= 4 {
            self.resource
                .send_adaptive_sync(if monitor.vrr_active.get() {
                    wlr::ZwlrOutputHeadV1AdaptiveSyncState::ENABLED
                } else {
                    wlr::ZwlrOutputHeadV1AdaptiveSyncState::DISABLED
                });
        }

        if monitor.enabled.get() {
            let current_mode = monitor.current_mode.get();
            for mw in self.modes.snapshot() {
                let m = mw.lock();

                if !m.valid() {
                    continue;
                }

                if m.mode == current_mode {
                    if let Some(mode) = m.mode.try_pin() {
                        log!(
                            Debug,
                            "  | sending current mode for {}: {}x{}@{}",
                            monitor.name.get(),
                            mode.pixel_size.x,
                            mode.pixel_size.y,
                            mode.refresh_rate
                        );
                    } else {
                        log!(
                            Debug,
                            "  | sending current mode for {}: null (fake)",
                            monitor.name.get()
                        );
                    }
                    self.resource.send_current_mode(&m.resource);
                    break;
                }
            }
        }
    }

    /// Builds the and send new mode.
    fn make_and_send_new_mode(&self, mode: Sp<OutputMode>) {
        let resource = make_shared_cyclic(|r| {
            OutputModeResource::new(
                r,
                wlr::ZwlrOutputModeV1::new(&self.resource.client(), self.resource.version(), 0),
                mode.clone(),
            )
        });
        let proto = PROTO_OUTPUT_MANAGEMENT.pin();
        proto.modes.push(resource.clone());

        if !resource.good() {
            self.resource.no_memory();
            let removed = proto.modes.pop();
            drop(removed);
            return;
        }
        drop(proto);

        self.modes.push(resource.downgrade());
        self.resource.send_mode(&resource.resource);
        resource.send_all_data();
    }

    /// Returns the monitor.
    pub fn monitor(&self) -> MonitorSp {
        self.monitor.get().lock()
    }
}

/// The output configuration head.
pub struct OutputConfigurationHead {
    pub state: Mut<WlrManagerOutputState>,

    pub(crate) resource: Sp<wlr::ZwlrOutputConfigurationHeadV1>,
    pub(crate) monitor: Mut<MonitorWp>,
}

impl Object for OutputConfigurationHead {}
hyperwm_utils::impl_castable!(OutputConfigurationHead);

/// The `ALREADY_SET` check of every configuration head property.
fn already_set(this: &OutputConfigurationHead, property: u32) -> bool {
    if this.state.borrow().committed_properties & property != 0 {
        this.resource.error(
            wlr::ZwlrOutputConfigurationHeadV1Error::ALREADY_SET,
            "Property already set",
        );
        return true;
    }
    false
}

impl OutputConfigurationHead {
    /// Creates the configuration head for `monitor`; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<OutputConfigurationHead>,
        resource: Sp<wlr::ZwlrOutputConfigurationHeadV1>,
        p_monitor: MonitorSp,
    ) -> OutputConfigurationHead {
        let s = OutputConfigurationHead {
            state: Mut::new(WlrManagerOutputState::default()),
            resource,
            monitor: Mut::new(p_monitor.downgrade()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT
                    .pin()
                    .destroy_resource_configuration_head(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_mode(move |_r, output_mode| {
            let this = t.pin();
            let mode = PROTO_OUTPUT_MANAGEMENT
                .pin()
                .mode_from_resource(output_mode);

            if !mode.valid() || !mode.get_mode().valid() {
                log!(Err, "No mode in setMode??");
                return;
            }

            let Some(monitor) = this.monitor.get().try_pin() else {
                log!(Err, "setMode on inert resource");
                return;
            };

            if already_set(&this, OUTPUT_HEAD_COMMITTED_MODE) {
                return;
            }

            {
                let mut state = this.state.borrow_mut();
                state.committed_properties |= OUTPUT_HEAD_COMMITTED_MODE;
                state.mode = mode.downgrade();
            }

            let m = mode.get_mode();
            log!(
                Debug,
                " | configHead for {}: set mode to {}x{}@{}",
                monitor.name.get(),
                m.pixel_size.x,
                m.pixel_size.y,
                m.refresh_rate
            );
        });

        let t = this.clone();
        s.resource.set_set_custom_mode(move |_r, w, h, refresh| {
            let this = t.pin();
            let Some(monitor) = this.monitor.get().try_pin() else {
                log!(Err, "setCustomMode on inert resource");
                return;
            };

            if already_set(&this, OUTPUT_HEAD_COMMITTED_CUSTOM_MODE) {
                return;
            }

            if w <= 0 || h <= 0 || refresh < 0 {
                this.resource.error(
                    wlr::ZwlrOutputConfigurationHeadV1Error::INVALID_CUSTOM_MODE,
                    "Invalid mode",
                );
                return;
            }

            let mut refresh = refresh;
            if refresh == 0 {
                log!(
                    Debug,
                    " | configHead for {}: refreshRate 0, using old refresh rate of {:.2}Hz",
                    monitor.name.get(),
                    monitor.refresh_rate.get()
                );
                refresh = (monitor.refresh_rate.get() * 1000.0).round() as i32;
            }

            {
                let mut state = this.state.borrow_mut();
                state.committed_properties |= OUTPUT_HEAD_COMMITTED_CUSTOM_MODE;
                state.custom_mode = WlrManagerCustomMode {
                    size: Vector2D::from_i32(w, h),
                    refresh: refresh as u32,
                };
            }

            log!(
                Debug,
                " | configHead for {}: set custom mode to {}x{}@{}",
                monitor.name.get(),
                w,
                h,
                refresh
            );
        });

        let t = this.clone();
        s.resource.set_set_position(move |_r, x, y| {
            let this = t.pin();
            let Some(monitor) = this.monitor.get().try_pin() else {
                log!(Err, "setMode on inert resource");
                return;
            };

            if already_set(&this, OUTPUT_HEAD_COMMITTED_POSITION) {
                return;
            }

            {
                let mut state = this.state.borrow_mut();
                state.committed_properties |= OUTPUT_HEAD_COMMITTED_POSITION;
                state.position = Vector2D::from_i32(x, y);
            }

            log!(
                Debug,
                " | configHead for {}: set pos to {}, {}",
                monitor.name.get(),
                x,
                y
            );
        });

        let t = this.clone();
        s.resource.set_set_transform(move |_r, transform| {
            let this = t.pin();
            let Some(monitor) = this.monitor.get().try_pin() else {
                log!(Err, "setMode on inert resource");
                return;
            };

            if already_set(&this, OUTPUT_HEAD_COMMITTED_TRANSFORM) {
                return;
            }

            let raw = transform.0 as i32;
            if !(0..=7).contains(&raw) {
                this.resource.error(
                    wlr::ZwlrOutputConfigurationHeadV1Error::INVALID_TRANSFORM,
                    "Invalid transform",
                );
                return;
            }

            {
                let mut state = this.state.borrow_mut();
                state.committed_properties |= OUTPUT_HEAD_COMMITTED_TRANSFORM;
                state.transform = transform;
            }

            log!(
                Debug,
                " | configHead for {}: set transform to {}",
                monitor.name.get(),
                raw
            );
        });

        let t = this.clone();
        s.resource.set_set_scale(move |_r, scale_| {
            let this = t.pin();
            let Some(monitor) = this.monitor.get().try_pin() else {
                log!(Err, "setMode on inert resource");
                return;
            };

            if already_set(&this, OUTPUT_HEAD_COMMITTED_SCALE) {
                return;
            }

            let scale = scale_.to_f64();

            if !(0.1..=10.0).contains(&scale) {
                this.resource.error(
                    wlr::ZwlrOutputConfigurationHeadV1Error::INVALID_SCALE,
                    "Invalid scale",
                );
                return;
            }

            {
                let mut state = this.state.borrow_mut();
                state.committed_properties |= OUTPUT_HEAD_COMMITTED_SCALE;
                state.scale = scale as f32;
            }

            log!(
                Debug,
                " | configHead for {}: set scale to {:.2}",
                monitor.name.get(),
                scale
            );
        });

        let t = this.clone();
        s.resource.set_set_adaptive_sync(move |_r, as_| {
            let this = t.pin();
            let Some(monitor) = this.monitor.get().try_pin() else {
                log!(Err, "setMode on inert resource");
                return;
            };

            if already_set(&this, OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC) {
                return;
            }

            if as_.0 > 1 {
                this.resource.error(
                    wlr::ZwlrOutputConfigurationHeadV1Error::INVALID_ADAPTIVE_SYNC_STATE,
                    "Invalid adaptive sync state",
                );
                return;
            }

            {
                let mut state = this.state.borrow_mut();
                state.committed_properties |= OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC;
                state.adaptive_sync = as_.0 != 0;
            }

            log!(
                Debug,
                " | configHead for {}: set adaptiveSync to {}",
                monitor.name.get(),
                as_.0
            );
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The output configuration.
pub struct OutputConfiguration {
    pub(crate) resource: Sp<wlr::ZwlrOutputConfigurationV1>,
    pub(crate) heads: Mut<Vec<Wp<OutputConfigurationHead>>>,
    pub(crate) owner: Wp<OutputManager>,
    pub(crate) self_: Mut<Wp<OutputConfiguration>>,
}

impl Object for OutputConfiguration {}
hyperwm_utils::impl_castable!(OutputConfiguration);

impl OutputConfiguration {
    /// Creates the configuration for a manager; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<OutputConfiguration>,
        resource: Sp<wlr::ZwlrOutputConfigurationV1>,
        owner: Sp<OutputManager>,
    ) -> OutputConfiguration {
        let s = OutputConfiguration {
            resource,
            heads: Mut::new(Vec::new()),
            owner: owner.downgrade(),
            self_: Mut::new(Wp::null()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT
                    .pin()
                    .destroy_resource_configuration(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_OUTPUT_MANAGEMENT
                    .pin()
                    .destroy_resource_configuration(&this);
            }
        });

        let t = this.clone();
        s.resource.set_enable_head(move |_r, id, output_head| {
            let this = t.pin();
            let head = PROTO_OUTPUT_MANAGEMENT
                .pin()
                .head_from_resource(output_head);

            if !head.valid() {
                log!(Err, "No head in setEnableHead??");
                return;
            }

            let pmonitor = head.monitor();

            if !pmonitor.valid() {
                log!(Err, "No monitor in setEnableHead??");
                return;
            }

            let resource = make_shared_cyclic(|c| {
                OutputConfigurationHead::new(
                    c,
                    wlr::ZwlrOutputConfigurationHeadV1::new(
                        &this.resource.client(),
                        this.resource.version(),
                        id,
                    ),
                    pmonitor.clone(),
                )
            });
            let proto = PROTO_OUTPUT_MANAGEMENT.pin();
            proto.configuration_heads.push(resource.clone());

            if !resource.good() {
                this.resource.no_memory();
                let removed = proto.configuration_heads.pop();
                drop(removed);
                return;
            }
            drop(proto);

            this.heads.push(resource.downgrade());

            log!(
                Debug,
                "enableHead on {}. For now, doing nothing. Waiting for apply().",
                pmonitor.name.get()
            );
        });

        let t = this.clone();
        s.resource.set_disable_head(move |_r, output_head| {
            let this = t.pin();
            let head = PROTO_OUTPUT_MANAGEMENT
                .pin()
                .head_from_resource(output_head);

            if !head.valid() {
                log!(Err, "No head in setDisableHead??");
                return;
            }

            let pmonitor = head.monitor();

            if !pmonitor.valid() {
                log!(Err, "No monitor in setDisableHead??");
                return;
            }

            log!(Debug, "disableHead on {}", pmonitor.name.get());

            let owner = this.owner.pin();
            let name = pmonitor.name.get();
            let mut new_state = owner
                .monitor_states
                .borrow()
                .get(&name)
                .cloned()
                .unwrap_or_default();

            new_state.enabled = false;

            monitor_rule_mgr().pin().schedule_reload();

            owner.monitor_states.borrow_mut().insert(name, new_state);
        });

        let t = this.clone();
        s.resource.set_test(move |_r| {
            let this = t.pin();
            let success = this.apply_test_configuration(true);

            if success {
                this.resource.send_succeeded();
            } else {
                this.resource.send_failed();
            }
        });

        let t = this.clone();
        s.resource.set_apply(move |_r| {
            let this = t.pin();
            let success = this.apply_test_configuration(false);

            if success {
                PROTO_OUTPUT_MANAGEMENT
                    .pin()
                    .pending_configuration_success_events
                    .push(this.self_.get());
            } else {
                this.resource.send_failed();
            }

            this.owner.pin().send_done();
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Applies the test configuration.
    fn apply_test_configuration(&self, test: bool) -> bool {
        if test {
            log!(
                Warn,
                "TODO: STUB: applyTestConfiguration for test not implemented, returning true."
            );
            return true;
        }

        log!(Debug, "Applying configuration");

        let Some(owner) = self.owner.try_pin() else {
            log!(Err, "apply_test_configuration: no owner?!");
            return false;
        };

        for headw in self.heads.snapshot() {
            let head = headw.lock();

            if !head.valid() {
                continue;
            }

            let Some(pmonitor) = head.monitor.get().try_pin() else {
                continue;
            };

            log!(Debug, "Saving config for monitor {}", pmonitor.name.get());

            let name = pmonitor.name.get();
            let mut new_state = owner
                .monitor_states
                .borrow()
                .get(&name)
                .cloned()
                .unwrap_or_default();

            new_state.enabled = true;

            let state = head.state.borrow().clone();
            if state.committed_properties & OUTPUT_HEAD_COMMITTED_MODE != 0 {
                let mode = state.mode.pin().get_mode();
                new_state.resolution = mode.pixel_size;
                new_state.refresh = mode.refresh_rate;
                new_state.committed_properties |= OUTPUT_HEAD_COMMITTED_MODE;
                log!(
                    Debug,
                    " > Mode: {:.0}x{:.0}@{}mHz",
                    new_state.resolution.x,
                    new_state.resolution.y,
                    new_state.refresh
                );
            } else if state.committed_properties & OUTPUT_HEAD_COMMITTED_CUSTOM_MODE != 0 {
                new_state.resolution = state.custom_mode.size;
                new_state.refresh = state.custom_mode.refresh;
                new_state.committed_properties |= OUTPUT_HEAD_COMMITTED_CUSTOM_MODE;
                log!(
                    Debug,
                    " > Custom mode: {:.0}x{:.0}@{}mHz",
                    new_state.resolution.x,
                    new_state.resolution.y,
                    new_state.refresh
                );
            }

            if state.committed_properties & OUTPUT_HEAD_COMMITTED_POSITION != 0 {
                new_state.position = state.position;
                new_state.committed_properties |= OUTPUT_HEAD_COMMITTED_POSITION;
                log!(
                    Debug,
                    " > Position: {:.0}, {:.0}",
                    state.position.x,
                    state.position.y
                );
            }

            if state.committed_properties & OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC != 0 {
                new_state.adaptive_sync = state.adaptive_sync;
                new_state.committed_properties |= OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC;
                log!(Debug, " > vrr: {}", new_state.adaptive_sync);
            }

            if state.committed_properties & OUTPUT_HEAD_COMMITTED_SCALE != 0 {
                new_state.scale = state.scale;
                new_state.committed_properties |= OUTPUT_HEAD_COMMITTED_SCALE;
                log!(Debug, " > scale: {:.2}", new_state.scale);
            }

            if state.committed_properties & OUTPUT_HEAD_COMMITTED_TRANSFORM != 0 {
                new_state.transform = state.transform;
                new_state.committed_properties |= OUTPUT_HEAD_COMMITTED_TRANSFORM;
                log!(Debug, " > transform: {}", new_state.transform.0 as u8);
            }

            // reset properties for next set.
            head.state.borrow_mut().committed_properties = 0;

            monitor_rule_mgr().pin().schedule_reload();

            owner.monitor_states.borrow_mut().insert(name, new_state);
        }

        log!(Debug, "Saved configuration");

        true
    }
}

/// The output management protocol: its global and bound objects.
pub struct OutputManagementProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<OutputManager>>>,
    pub(crate) heads: Mut<Vec<Sp<OutputHead>>>,
    pub(crate) modes: Mut<Vec<Sp<OutputModeResource>>>,
    pub(crate) configurations: Mut<Vec<Sp<OutputConfiguration>>>,
    pub(crate) configuration_heads: Mut<Vec<Sp<OutputConfigurationHead>>>,
    pub(crate) pending_configuration_success_events: Mut<Vec<Wp<OutputConfiguration>>>,
    pub(crate) state_reloaded: Mut<ListenerHandle>,
}

impl Object for OutputManagementProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(OutputManagementProtocol: dyn IWaylandProtocol);

impl OutputManagementProtocol {
    /// Creates the output management protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<OutputManagementProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> OutputManagementProtocol {
        let s = OutputManagementProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            heads: Mut::new(Vec::new()),
            modes: Mut::new(Vec::new()),
            configurations: Mut::new(Vec::new()),
            configuration_heads: Mut::new(Vec::new()),
            pending_configuration_success_events: Mut::new(Vec::new()),
            state_reloaded: Mut::new(ListenerHandle::default()),
        };

        let t = this.clone();
        s.state_reloaded.set(
            monitor_rule_mgr()
                .pin()
                .events
                .state_reloaded
                .listen(move |_| {
                    let Some(this) = t.try_pin() else {
                        return;
                    };
                    this.update_all_outputs();
                    this.send_pending_success_events();
                }),
        );

        s
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &OutputManager) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource head.
    fn destroy_resource_head(&self, resource: &OutputHead) {
        self.heads.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource mode.
    fn destroy_resource_mode(&self, resource: &OutputModeResource) {
        self.modes.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource configuration.
    fn destroy_resource_configuration(&self, resource: &OutputConfiguration) {
        self.configurations
            .erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource configuration head.
    fn destroy_resource_configuration_head(&self, resource: &OutputConfigurationHead) {
        self.configuration_heads
            .erase_if(|other| other.points_to(resource));
    }

    /// Updates the all outputs.
    fn update_all_outputs(&self) {
        for m in monitor_state().all_monitors() {
            for mgr in self.managers.snapshot() {
                mgr.ensure_monitor_sent(m.clone());
            }
        }
    }

    /// Returns the head from resource.
    fn head_from_resource(&self, r: &Resource) -> Sp<OutputHead> {
        for h in self.heads.snapshot() {
            if h.resource.resource().as_ref() == Some(r) {
                return h;
            }
        }

        Sp::null()
    }

    /// Returns the mode from resource.
    fn mode_from_resource(&self, r: &Resource) -> Sp<OutputModeResource> {
        for h in self.modes.snapshot() {
            if h.resource.resource().as_ref() == Some(r) {
                return h;
            }
        }

        Sp::null()
    }

    /// The saved output state for `p_monitor`; does not have to return one.
    pub fn get_output_state_for(&self, p_monitor: MonitorSp) -> Sp<WlrManagerSavedOutputState> {
        let name = p_monitor.name.get();
        for m in self.managers.snapshot() {
            let state = m.monitor_states.borrow().get(&name).cloned();
            let Some(state) = state else {
                continue;
            };

            return make_shared(state);
        }

        Sp::null()
    }

    /// Sends the pending success events event.
    pub fn send_pending_success_events(&self) {
        if self.pending_configuration_success_events.is_empty() {
            return;
        }

        log!(
            Debug,
            "Sending {} pending configuration success events",
            self.pending_configuration_success_events.len()
        );

        for config in self.pending_configuration_success_events.snapshot() {
            let Some(config) = config.try_pin() else {
                continue;
            };

            config.resource.send_succeeded();
        }

        self.pending_configuration_success_events.clear();
    }

    /// The managers (tests read their saved states).
    pub fn managers(&self) -> Vec<Sp<OutputManager>> {
        self.managers.snapshot()
    }
}

impl IWaylandProtocol for OutputManagementProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            OutputManager::new(this, wlr::ZwlrOutputManagerV1::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let removed = self.managers.pop();
            drop(removed);
            return;
        }

        resource.self_.set(resource.downgrade());
    }
}

global!(
    /// The process-wide `OutputManagementProtocol` instance.
    pub static PROTO_OUTPUT_MANAGEMENT: OutputManagementProtocol
);
