// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The bus listeners of the constructor are members (`bus_listeners`): they capture the protocol, which the compositor resets at teardown, and a static would outlive the bus.
// - The handles and managers are built with `make_shared_cyclic`/`make_unique_cyclic` because their handlers capture the object; `set_data` stores a `Wp<ForeignToplevelHandleWlr>`.
// - The bus listeners iterate `Wp`s of the managers taken before the loop (a handler may destroy a manager), as the `Up`s are not copyable.
// - The states array is a `Vec<u8>` of native-endian 32-bit words; `res()` returns the `Option<Resource>` of the handle.
// - `send_monitor` skips an output resource whose `wl_output` the client already destroyed.
// - `window_from_handle_resource` returns null for a resource that is not a live handle.
// - The IPC event socket is reached through `try_pin()`: the compositor creates it at startup, and code that runs without one (tests) posts nothing.
// - Window damage goes through `try_pin()` (no damage without a renderer; none is installed in tests of other units).

use hyperwm_protocols::wlr_foreign_toplevel_management_unstable_v1 as wlr_foreign_toplevel;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared_cyclic, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::{
    ClientFullscreenRequest, ClientFullscreenRequestOrigin, valid_mapped,
};
use crate::event::event_bus::bus;
use crate::ipc::s2::s2::{Event as S2Event, sock};
use crate::log;
use crate::macros::MONITOR_INVALID;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::protocols::core::output::{WlOutputResource, proto_outputs};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::MonitorId;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The foreign toplevel handle wlr.
pub struct ForeignToplevelHandleWlr {
    resource: Sp<wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1>,
    window: WindowWp,
    closed: Mut<bool>,
    last_monitor_id: Mut<MonitorId>,
}

impl Object for ForeignToplevelHandleWlr {}
hyperwm_utils::impl_castable!(ForeignToplevelHandleWlr);

impl ForeignToplevelHandleWlr {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ForeignToplevelHandleWlr>,
        resource: Sp<wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1>,
        p_window: WindowSp,
    ) -> ForeignToplevelHandleWlr {
        let s = ForeignToplevelHandleWlr {
            resource,
            window: p_window.downgrade(),
            closed: Mut::new(false),
            last_monitor_id: Mut::new(MONITOR_INVALID),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_on_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL_WLR.pin().destroy_handle(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL_WLR.pin().destroy_handle(&this);
            }
        });

        let t = this.clone();
        s.resource.set_activate(move |_p, _seat| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            // these requests bypass the config'd stuff cuz it's usually like
            // window switchers and shit
            pwindow.activate(true);
            G_INPUT_MANAGER.pin().simulate_mouse_movement();
        });

        let t = this.clone();
        s.resource.set_set_fullscreen(move |_p, output| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            let mut monitor_id: Option<MonitorId> = None;
            if let Some(output) = output {
                let output = WlOutputResource::from_resource(output);
                if output.is_null() {
                    log!(
                        Err,
                        "Client requested foreign toplevel output on an invalid output resource"
                    );
                    return;
                }

                if !output.monitor.get().expired() {
                    monitor_id = Some(output.monitor.get().lock().id.get());
                }
            }

            pwindow.request_client_fullscreen(&ClientFullscreenRequest {
                fullscreen: Some(true),
                fullscreen_monitor: monitor_id,
                origin: ClientFullscreenRequestOrigin::ForeignToplevel,
                ..ClientFullscreenRequest::default()
            });
            if pwindow.mapped() {
                if let Some(renderer) = G_RENDERER.try_pin() {
                    renderer.damage_window(&pwindow, false);
                }
            }
        });

        let t = this.clone();
        s.resource.set_unset_fullscreen(move |_p| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            pwindow.request_client_fullscreen(&ClientFullscreenRequest {
                fullscreen: Some(false),
                origin: ClientFullscreenRequestOrigin::ForeignToplevel,
                ..ClientFullscreenRequest::default()
            });
        });

        let t = this.clone();
        s.resource.set_set_maximized(move |_p| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            pwindow.request_client_fullscreen(&ClientFullscreenRequest {
                maximized: Some(true),
                origin: ClientFullscreenRequestOrigin::ForeignToplevel,
                ..ClientFullscreenRequest::default()
            });
        });

        let t = this.clone();
        s.resource.set_unset_maximized(move |_p| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            pwindow.request_client_fullscreen(&ClientFullscreenRequest {
                maximized: Some(false),
                origin: ClientFullscreenRequestOrigin::ForeignToplevel,
                ..ClientFullscreenRequest::default()
            });
        });

        let t = this.clone();
        s.resource.set_set_minimized(move |_p| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            if !pwindow.mapped() {
                return;
            }

            if let Some(sock) = sock().try_pin() {
                sock.post_event(S2Event {
                    event: "minimized".to_owned(),
                    data: format!("{:x},1", pwindow.addr()),
                });
            }
            bus().events.window.minimize.emit((pwindow, true));
        });

        let t = this.clone();
        s.resource.set_unset_minimized(move |_p| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            if !pwindow.mapped() {
                return;
            }

            if let Some(sock) = sock().try_pin() {
                sock.post_event(S2Event {
                    event: "minimized".to_owned(),
                    data: format!("{:x},0", pwindow.addr()),
                });
            }
            bus().events.window.minimize.emit((pwindow, false));
        });

        let t = this.clone();
        s.resource.set_close(move |_p| {
            let pwindow = t.pin().window.lock();

            if pwindow.is_null() {
                return;
            }

            // HyperWM: a taskbar's close goes to the background while HyperDE's background state is on
            // (docs/BACKGROUND.md section 3.1).
            crate::home::background::close_by_user(&pwindow);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the window.
    pub fn window(&self) -> WindowSp {
        self.window.lock()
    }

    /// Returns the res.
    pub fn res(&self) -> Option<Resource> {
        self.resource.resource()
    }

    /// Sends the monitor event.
    fn send_monitor(&self, p_monitor: &MonitorSp) {
        if self.last_monitor_id.get() == p_monitor.id.get() {
            return;
        }

        let client = self.resource.client();

        let plastmonitor = monitor_state().query().id(self.last_monitor_id.get()).run();
        if plastmonitor.valid() {
            let name = plastmonitor.name.get();
            if let Some(output) = proto_outputs(|o| o.get(&name).cloned()) {
                let oldresources = output.output_resources_from(&client);

                if !oldresources.is_empty() {
                    for r in &oldresources {
                        if let Some(res) = r.get_resource().resource() {
                            self.resource.send_output_leave_raw(&res);
                        }
                    }
                }
            }
        }

        let name = p_monitor.name.get();
        if let Some(output) = proto_outputs(|o| o.get(&name).cloned()) {
            let newresources = output.output_resources_from(&client);

            if !newresources.is_empty() {
                for r in &newresources {
                    if let Some(res) = r.get_resource().resource() {
                        self.resource.send_output_enter_raw(&res);
                    }
                }
            }
        }

        self.last_monitor_id.set(p_monitor.id.get());
    }

    /// Sends the state event.
    fn send_state(&self) {
        let pwindow = self.window.lock();

        if pwindow.is_null() || !pwindow.workspace.get().valid() || !pwindow.mapped() {
            return;
        }

        let mut state: Vec<u8> = Vec::new();

        if pwindow == focus_state().window() {
            state.extend_from_slice(
                &wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1State::ACTIVATED
                    .0
                    .to_ne_bytes(),
            );
        }

        let controller = fullscreen_controller();
        if controller.is_fullscreen(&pwindow) {
            let value = if controller.get_fullscreen_modes(&pwindow).internal
                == FullscreenMode::Fullscreen
            {
                wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1State::FULLSCREEN
            } else {
                wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1State::MAXIMIZED
            };
            state.extend_from_slice(&value.0.to_ne_bytes());
        }

        // HyperWM: a window hidden under the desktop or in the background is minimized for task bars (docs/HOME.md section 3, docs/BACKGROUND.md section 4).
        if crate::home::hidden_state::hidden_reasons(&pwindow).any() {
            state.extend_from_slice(
                &wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1State::MINIMIZED
                    .0
                    .to_ne_bytes(),
            );
        }

        self.resource.send_state(&state);
    }
}

/// The foreign toplevel wlr manager.
pub struct ForeignToplevelWlrManager {
    resource: Sp<wlr_foreign_toplevel::ZwlrForeignToplevelManagerV1>,
    finished: Mut<bool>,
    /// READ-ONLY
    last_focus: Mut<WindowWp>,
    handles: Mut<Vec<Wp<ForeignToplevelHandleWlr>>>,
}

impl Object for ForeignToplevelWlrManager {}
hyperwm_utils::impl_castable!(ForeignToplevelWlrManager);

impl ForeignToplevelWlrManager {
    /// Creates the manager resource; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<ForeignToplevelWlrManager>,
        resource: Sp<wlr_foreign_toplevel::ZwlrForeignToplevelManagerV1>,
    ) -> ForeignToplevelWlrManager {
        let s = ForeignToplevelWlrManager {
            resource,
            finished: Mut::new(false),
            last_focus: Mut::new(Wp::null()),
            handles: Mut::new(Vec::new()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_h| {
            if let Some(this) = t.try_pin() {
                PROTO_FOREIGN_TOPLEVEL_WLR
                    .pin()
                    .on_manager_resource_destroy(&this);
            }
        });

        let t = this.clone();
        s.resource.set_stop(move |_h| {
            let this = t.pin();
            this.resource.send_finished();
            this.finished.set(true);
            log!(Debug, "ForeignToplevelWlrManager: finished");
            PROTO_FOREIGN_TOPLEVEL_WLR
                .pin()
                .on_manager_resource_destroy(&this);
        });

        for w in window_state().windows() {
            if !PROTO_FOREIGN_TOPLEVEL_WLR
                .pin()
                .window_valid_for_foreign(&w)
            {
                continue;
            }

            s.on_map(&w);
        }

        s.last_focus.set(focus_state().window().downgrade());

        s
    }

    /// Handles map.
    pub fn on_map(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let newhandle = make_shared_cyclic(|this| {
            ForeignToplevelHandleWlr::new(
                this,
                wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                p_window.clone(),
            )
        });
        PROTO_FOREIGN_TOPLEVEL_WLR
            .pin()
            .handles
            .push(newhandle.clone());

        if !newhandle.good() {
            log!(Err, "Couldn't create a foreign handle");
            self.resource.no_memory();
            PROTO_FOREIGN_TOPLEVEL_WLR.pin().handles.pop();
            return;
        }

        log!(Debug, "Newly mapped window {:016x}", p_window.addr());
        self.resource.send_toplevel(&newhandle.resource);
        newhandle
            .resource
            .send_app_id(&p_window.metadata().app_id());
        newhandle.resource.send_title(&p_window.metadata().title());
        let pmonitor = p_window.monitor.get().lock();
        if pmonitor.valid() {
            newhandle.send_monitor(&pmonitor);
        }
        newhandle.send_state();
        newhandle.resource.send_done();

        self.handles.push(newhandle.downgrade());
    }

    /// Handles the for window.
    fn handle_for_window(&self, p_window: &WindowSp) -> Sp<ForeignToplevelHandleWlr> {
        self.handles.erase_if(|wp| wp.expired());
        self.handles
            .find(|h| h.pin().window() == *p_window)
            .map(|h| h.lock())
            .unwrap_or_default()
    }

    /// Handles title.
    pub fn on_title(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() {
            return;
        }

        h.resource.send_title(&p_window.metadata().title());
        h.resource.send_done();
    }

    /// Handles class.
    pub fn on_class(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() {
            return;
        }

        h.resource.send_app_id(&p_window.metadata().app_id());
        h.resource.send_done();
    }

    /// Handles unmap.
    pub fn on_unmap(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() {
            return;
        }

        h.resource.send_closed();
        h.resource.send_done();
        h.closed.set(true);
    }

    /// Handles move monitor.
    pub fn on_move_monitor(&self, p_window: &WindowSp, p_monitor: &MonitorSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() || !p_monitor.valid() {
            return;
        }

        h.send_monitor(p_monitor);
        h.resource.send_done();
    }

    /// Handles fullscreen.
    pub fn on_fullscreen(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() {
            return;
        }

        h.send_state();
        h.resource.send_done();
    }

    /// Handles new focus.
    pub fn on_new_focus(&self, p_window: &WindowSp) {
        if self.finished.get() {
            return;
        }

        let hold = self.handle_for_window(&self.last_focus.lock());
        if hold.valid() {
            hold.send_state();
            hold.resource.send_done();
        }

        self.last_focus.set(p_window.downgrade());

        let h = self.handle_for_window(p_window);
        if !h.valid() || h.closed.get() {
            return;
        }

        h.send_state();
        h.resource.send_done();
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The foreign toplevel wlr protocol: its global and bound objects.
pub struct ForeignToplevelWlrProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Up<ForeignToplevelWlrManager>>>,
    handles: Mut<Vec<Sp<ForeignToplevelHandleWlr>>>,
    /// The bus listeners of the protocol constructor.
    bus_listeners: Mut<Vec<ListenerHandle>>,
}

impl Object for ForeignToplevelWlrProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ForeignToplevelWlrProtocol: dyn IWaylandProtocol);

impl ForeignToplevelWlrProtocol {
    /// Creates the foreign toplevel wlr protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ForeignToplevelWlrProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ForeignToplevelWlrProtocol {
        let s = ForeignToplevelWlrProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            handles: Mut::new(Vec::new()),
            bus_listeners: Mut::new(Vec::new()),
        };

        let events = &bus().events;

        let t = this.clone();
        s.bus_listeners
            .push(events.window.open.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_map(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.close.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_unmap(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.title.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_title(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.active.listen(move |(window, _reason)| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if window.valid() && !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_new_focus(window);
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.move_to_workspace.listen(move |(window, ws)| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !ws.valid() {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_move_monitor(window, &ws.monitor.get().lock());
                    }
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(events.window.fullscreen.listen(move |window| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if !this.window_valid_for_foreign(window) {
                    return;
                }

                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_fullscreen(window);
                    }
                }
            }));

        s
    }

    /// HyperWM: sends `window`'s state again with a `done` to every manager,
    /// after its hidden state changed (the minimized state, docs/HOME.md
    /// section 3).
    pub fn refresh_state(&self, window: &WindowSp) {
        if !self.window_valid_for_foreign(window) {
            return;
        }

        for m in self.manager_refs() {
            if let Some(m) = m.try_pin() {
                m.on_fullscreen(window);
            }
        }
    }

    /// The managers, as `Wp`s taken before a loop that calls out.
    fn manager_refs(&self) -> Vec<Wp<ForeignToplevelWlrManager>> {
        self.managers
            .borrow()
            .iter()
            .map(|m| m.downgrade())
            .collect()
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, mgr: &ForeignToplevelWlrManager) {
        self.managers.erase_if(|other| other.points_to(mgr));
    }

    /// Destroys the handle.
    fn destroy_handle(&self, handle: &ForeignToplevelHandleWlr) {
        self.handles.erase_if(|other| other.points_to(handle));
    }

    /// Returns the window from handle resource.
    pub fn window_from_handle_resource(&self, res: &Resource) -> WindowSp {
        let handle = wlr_foreign_toplevel::ZwlrForeignToplevelHandleV1::from_resource(res);
        if handle.is_null() {
            return Sp::null();
        }
        match handle.data::<Wp<ForeignToplevelHandleWlr>>() {
            Some(data) => match data.try_pin() {
                Some(data) => data.window(),
                None => Sp::null(),
            },
            None => Sp::null(),
        }
    }

    /// Returns whether window valid for foreign.
    fn window_valid_for_foreign(&self, p_window: &WindowSp) -> bool {
        // HyperWM: a kiosk window is not listed (docs/KIOSK.md section 3)
        valid_mapped(p_window)
            && !p_window.backend().traits().override_redirect
            && !crate::kiosk::kiosk_manager::is_kiosk_window(p_window)
    }
}

impl IWaylandProtocol for ForeignToplevelWlrProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let up = make_unique_cyclic(|this| {
            ForeignToplevelWlrManager::new(
                this,
                wlr_foreign_toplevel::ZwlrForeignToplevelManagerV1::new(client, ver, id),
            )
        });
        let resource = up.downgrade();
        self.managers.push(up);

        if !resource.pin().good() {
            log!(Err, "Couldn't create a foreign list");
            client.post_no_memory();
            self.managers.pop();
        }
    }
}

global!(
    /// The process-wide `ForeignToplevelWlrProtocol` instance.
    pub static PROTO_FOREIGN_TOPLEVEL_WLR: ForeignToplevelWlrProtocol
);
