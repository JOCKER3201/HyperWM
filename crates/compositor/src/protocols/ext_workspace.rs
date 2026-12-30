// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The generated workspace wrappers are `Sp`s (docs/API.md, section 8); the protocol objects are `Up`s built with `make_unique_cyclic` because their handlers capture the object, and `self_` is that `Wp`.
// - The bus listeners of the constructor are members (`bus_listeners`): they capture the protocol, which the compositor resets at teardown, and a static would outlive the bus.
// - The protocol's vectors of `Up`s are iterated through `Wp`s taken before a loop that calls out (a handler may destroy an object), as the `Up`s are not copyable.
// - The coordinates array is a `Vec<u8>` of native-endian 32-bit words; `set_data` stores the object's `Wp`.
// - `change_workspace` and `set_special_workspace` are called with their default arguments written out.

use hyperwm_protocols::ext_workspace_v1 as ext_workspace;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WorkspaceSp, WorkspaceWp};
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::protocols::core::output::proto_outputs;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::placement_controller::placement_controller;
use crate::state::workspace::state::state as workspace_state;
use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};

/// The signal listeners of the ext workspace group resource.
#[derive(Default)]
struct ExtWorkspaceGroupResourceListeners {
    destroyed: ListenerHandle,
    output_bound: ListenerHandle,
}

/// The ext workspace group resource.
pub struct ExtWorkspaceGroupResource {
    /// The monitor.
    pub monitor: MonitorWp,

    self_: Wp<ExtWorkspaceGroupResource>,
    manager: Wp<ExtWorkspaceManagerResource>,
    resource: Sp<ext_workspace::ExtWorkspaceGroupHandleV1>,

    listeners: Mut<ExtWorkspaceGroupResourceListeners>,
}

impl Object for ExtWorkspaceGroupResource {}
hyperwm_utils::impl_castable!(ExtWorkspaceGroupResource);

impl ExtWorkspaceGroupResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtWorkspaceGroupResource>,
        manager: Wp<ExtWorkspaceManagerResource>,
        resource: Sp<ext_workspace::ExtWorkspaceGroupHandleV1>,
        monitor: MonitorWp,
    ) -> ExtWorkspaceGroupResource {
        let s = ExtWorkspaceGroupResource {
            monitor,
            self_: this.clone(),
            manager,
            resource,
            listeners: Mut::new(ExtWorkspaceGroupResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());
        s.manager.pin().resource.send_workspace_group(&s.resource);

        let t = this.clone();
        s.listeners.borrow_mut().destroyed = bus().events.monitor.destroy_mon.listen(move |m| {
            let Some(this) = t.try_pin() else {
                return;
            };
            if *m != this.monitor {
                return;
            }
            this.resource.send_removed();
        });

        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_WORKSPACE.pin().destroy_group(&this.self_);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_WORKSPACE.pin().destroy_group(&this.self_);
            }
        });

        s.resource
            .send_capabilities(ext_workspace::ExtWorkspaceGroupHandleV1GroupCapabilities(0));

        let name = s.monitor.pin().name.get();
        let Some(output) = proto_outputs(|o| o.get(&name).cloned()) else {
            return s;
        };

        let resources = output.output_resources_from(&s.resource.client());
        if !resources.is_empty() {
            for r in &resources {
                if let Some(res) = r.get_resource().resource() {
                    s.resource.send_output_enter_raw(&res);
                }
            }
        }

        let t = this.clone();
        s.listeners.borrow_mut().output_bound = output.events.output_bound.listen(move |output| {
            let Some(this) = t.try_pin() else {
                return;
            };
            if output.client() != Some(this.resource.client()) {
                return;
            }

            if let Some(res) = output.get_resource().resource() {
                this.resource.send_output_enter_raw(&res);
            }

            if let Some(manager) = this.manager.try_pin() {
                manager.schedule_done();
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid()
    }

    /// Builds the object from the resource.
    pub fn from_resource(resource: &Resource) -> Wp<ExtWorkspaceGroupResource> {
        let handle = ext_workspace::ExtWorkspaceGroupHandleV1::from_resource(resource);
        if handle.is_null() {
            return Wp::null();
        }
        match handle.data::<Wp<ExtWorkspaceGroupResource>>() {
            Some(data) => match data.try_pin() {
                Some(data) => data.self_.clone(),
                None => Wp::null(),
            },
            None => Wp::null(),
        }
    }

    /// Sends to workspaces.
    pub fn send_to_workspaces(&self) {
        let manager = self.manager.pin();
        manager.send_group_to_workspaces(&self.self_);
        manager.schedule_done();
    }

    /// Handles workspace enter.
    pub fn workspace_enter(&self, handle: &Sp<ext_workspace::ExtWorkspaceHandleV1>) {
        self.resource.send_workspace_enter(handle);
    }

    /// Handles workspace leave.
    pub fn workspace_leave(&self, handle: &Sp<ext_workspace::ExtWorkspaceHandleV1>) {
        self.resource.send_workspace_leave(handle);
    }
}

/// The ext workspace pending state.
#[derive(Default)]
struct ExtWorkspacePendingState {
    activate: bool,
    deactivate: bool,
    target_monitor: MonitorWp,
}

/// The signal listeners of the ext workspace resource.
#[derive(Default)]
struct ExtWorkspaceResourceListeners {
    destroyed: ListenerHandle,
    active_changed: ListenerHandle,
    monitor_changed: ListenerHandle,
    renamed: ListenerHandle,
    id_changed: ListenerHandle,
}

/// The ext workspace resource.
pub struct ExtWorkspaceResource {
    self_: Wp<ExtWorkspaceResource>,
    manager: Wp<ExtWorkspaceManagerResource>,
    resource: Sp<ext_workspace::ExtWorkspaceHandleV1>,
    group: Mut<Wp<ExtWorkspaceGroupResource>>,
    workspace: WorkspaceWp,
    /// Whether the last state event carried the urgent flag (urgency changes are pushed only when this differs).
    urgent_sent: Mut<bool>,

    pending_state: Mut<ExtWorkspacePendingState>,

    listeners: Mut<ExtWorkspaceResourceListeners>,
}

impl Object for ExtWorkspaceResource {}
hyperwm_utils::impl_castable!(ExtWorkspaceResource);

impl ExtWorkspaceResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtWorkspaceResource>,
        manager: Wp<ExtWorkspaceManagerResource>,
        resource: Sp<ext_workspace::ExtWorkspaceHandleV1>,
        workspace: WorkspaceWp,
    ) -> ExtWorkspaceResource {
        let s = ExtWorkspaceResource {
            self_: this.clone(),
            manager,
            resource,
            group: Mut::new(Wp::null()),
            workspace,
            urgent_sent: Mut::new(false),
            pending_state: Mut::new(ExtWorkspacePendingState::default()),
            listeners: Mut::new(ExtWorkspaceResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());
        s.manager.pin().resource.send_workspace(&s.resource);

        let ws = s.workspace.pin();

        let t = this.clone();
        s.listeners.borrow_mut().destroyed = ws.events.destroy.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let old_monitor = match this.group.get().try_pin() {
                Some(group) => group.monitor.clone(),
                None => MonitorWp::null(),
            };

            if let Some(group) = this.group.get().try_pin() {
                group.workspace_leave(&this.resource);
                this.group.reset();
            }

            this.resource.send_removed();

            if let Some(manager) = this.manager.try_pin() {
                manager.send_coordinates_for_group(&old_monitor, &this.self_);
                manager.schedule_done();
            }
        });

        let t = this.clone();
        s.listeners.borrow_mut().active_changed = ws.events.active_changed.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.send_state();
            this.send_capabilities();
        });

        let t = this.clone();
        s.listeners.borrow_mut().monitor_changed = ws.events.monitor_changed.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let old_monitor = match this.group.get().try_pin() {
                Some(group) => group.monitor.clone(),
                None => MonitorWp::null(),
            };
            this.send_group();
            if let Some(manager) = this.manager.try_pin() {
                manager.send_coordinates_for_group(&old_monitor, &Wp::null());
                manager
                    .send_coordinates_for_group(&this.workspace.pin().monitor.get(), &Wp::null());
            }
        });

        let t = this.clone();
        s.listeners.borrow_mut().renamed = ws.events.renamed.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.resource
                .send_name(&this.workspace.pin().display_name());

            if let Some(manager) = this.manager.try_pin() {
                manager.schedule_done();
            }
        });

        let t = this.clone();
        s.listeners.borrow_mut().id_changed = ws.events.id_changed.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.resource
                .send_name(&this.workspace.pin().display_name());

            if let Some(manager) = this.manager.try_pin() {
                manager
                    .send_coordinates_for_group(&this.workspace.pin().monitor.get(), &Wp::null());
                manager.schedule_done();
            }
        });

        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_WORKSPACE.pin().destroy_workspace(&this.self_);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_WORKSPACE.pin().destroy_workspace(&this.self_);
            }
        });

        let t = this.clone();
        s.resource
            .set_activate(move |_| t.pin().pending_state.borrow_mut().activate = true);
        let t = this.clone();
        s.resource
            .set_deactivate(move |_| t.pin().pending_state.borrow_mut().deactivate = true);

        let t = this.clone();
        s.resource.set_assign(move |_, group_resource| {
            let group = ExtWorkspaceGroupResource::from_resource(group_resource);

            if let Some(group) = group.try_pin() {
                t.pin().pending_state.borrow_mut().target_monitor = group.monitor.clone();
            }
        });

        s.resource.send_name(&ws.display_name());
        drop(ws);

        s.send_state();
        s.send_capabilities();
        s.send_group();

        s.manager.pin().schedule_done();

        s
    }

    /// Sends the coordinates event.
    fn send_coordinates(&self, numbered: bool) {
        let mut coordinates: Vec<u8> = Vec::new();

        let id = self.workspace.pin().id();
        if numbered {
            if let WorkspaceId::Numbered(numbered) = id {
                coordinates.extend_from_slice(&numbered.value.to_ne_bytes());
            }
        }

        self.resource.send_coordinates(&coordinates);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid()
    }

    /// Returns whether it is active.
    fn is_active(&self) -> bool {
        let Some(workspace) = self.workspace.try_pin() else {
            return false;
        };

        let Some(monitor) = workspace.monitor.get().try_pin() else {
            return false;
        };

        let cmp_workspace = if workspace.type_() == WorkspaceType::Special {
            monitor.active_special_workspace.get()
        } else {
            monitor.active_workspace.get()
        };
        self.workspace == cmp_workspace
    }

    /// Sends the state event.
    fn send_state(&self) {
        let mut state = 0u32;

        if self.is_active() {
            state |= ext_workspace::ExtWorkspaceHandleV1State::ACTIVE.0;
        }

        let workspace = self.workspace.pin();
        let urgent = workspace.has_urgent_window();
        if urgent {
            state |= ext_workspace::ExtWorkspaceHandleV1State::URGENT.0;
        }
        self.urgent_sent.set(urgent);

        if workspace.type_() == WorkspaceType::Special {
            state |= ext_workspace::ExtWorkspaceHandleV1State::HIDDEN.0;
        }
        drop(workspace);

        self.resource
            .send_state(ext_workspace::ExtWorkspaceHandleV1State(state));

        if let Some(manager) = self.manager.try_pin() {
            manager.schedule_done();
        }
    }

    /// Sends the state event when the urgent flag of the workspace differs from the one last sent.
    fn refresh_urgent(&self) {
        let Some(workspace) = self.workspace.try_pin() else {
            return;
        };
        let urgent = workspace.has_urgent_window();
        drop(workspace);

        if urgent != self.urgent_sent.get() {
            self.send_state();
        }
    }

    /// Sends the capabilities event.
    fn send_capabilities(&self) {
        let mut capabilities = ext_workspace::ExtWorkspaceHandleV1WorkspaceCapabilities::ASSIGN.0;
        let active = self.is_active();

        if !active {
            capabilities |= ext_workspace::ExtWorkspaceHandleV1WorkspaceCapabilities::ACTIVATE.0;
        }

        if active && self.workspace.pin().type_() == WorkspaceType::Special {
            capabilities |= ext_workspace::ExtWorkspaceHandleV1WorkspaceCapabilities::DEACTIVATE.0;
        }

        self.resource
            .send_capabilities(ext_workspace::ExtWorkspaceHandleV1WorkspaceCapabilities(
                capabilities,
            ));

        if let Some(manager) = self.manager.try_pin() {
            manager.schedule_done();
        }
    }

    /// Sends the group event.
    fn send_group(&self) {
        if let Some(group) = self.group.get().try_pin() {
            group.workspace_leave(&self.resource);
        }

        if let Some(manager) = self.manager.try_pin() {
            self.group
                .set(manager.find_group(&self.workspace.pin().monitor.get()));

            if let Some(group) = self.group.get().try_pin() {
                group.workspace_enter(&self.resource);
            }

            manager.schedule_done();
        }
    }

    /// Commits the object state.
    pub fn commit(&self) {
        // order is important

        let deactivate = self.pending_state.borrow().deactivate;
        if deactivate && self.is_active() && self.workspace.pin().type_() == WorkspaceType::Special
        {
            self.workspace
                .pin()
                .monitor
                .get()
                .pin()
                .set_special_workspace(WorkspaceSp::null(), false);
        }

        let target_monitor = self.pending_state.borrow().target_monitor.clone();
        if target_monitor.valid()
            && self.workspace.valid()
            && self.workspace.pin().monitor.get() != target_monitor
        {
            placement_controller().move_workspace_to_monitor(
                &self.workspace.lock(),
                &target_monitor.lock(),
                true,
                true,
                true,
            );
        }

        let activate = self.pending_state.borrow().activate;
        if activate && !self.is_active() && self.workspace.valid() {
            self.workspace.pin().monitor.get().pin().change_workspace(
                self.workspace.lock(),
                false,
                false,
                false,
            );
        }

        let mut pending = self.pending_state.borrow_mut();
        pending.activate = false;
        pending.deactivate = false;
        let old = std::mem::take(&mut pending.target_monitor);
        drop(pending);
        drop(old);
    }

    /// Returns the resource.
    pub fn resource(&self) -> Option<Resource> {
        self.resource.resource()
    }

    /// Returns the workspace.
    pub fn workspace(&self) -> WorkspaceSp {
        self.workspace.lock()
    }
}

/// The ext workspace manager resource.
pub struct ExtWorkspaceManagerResource {
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<ExtWorkspaceManagerResource>>,
    /// The generated protocol resource.
    pub resource: Sp<ext_workspace::ExtWorkspaceManagerV1>,

    done_scheduled: Mut<bool>,
}

impl Object for ExtWorkspaceManagerResource {}
hyperwm_utils::impl_castable!(ExtWorkspaceManagerResource);

impl ExtWorkspaceManagerResource {
    /// Creates the manager resource; built with `make_unique_cyclic` (the handlers read `self_`, which `init` sets).
    pub fn new(
        this: &Wp<ExtWorkspaceManagerResource>,
        resource: Sp<ext_workspace::ExtWorkspaceManagerV1>,
    ) -> ExtWorkspaceManagerResource {
        let s = ExtWorkspaceManagerResource {
            self_: Mut::new(Wp::null()),
            resource,
            done_scheduled: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_WORKSPACE.pin().destroy_manager(&this.self_.get());
            }
        });

        let t = this.clone();
        s.resource.set_stop(move |_| {
            let this = t.pin();
            this.resource.send_finished();
            PROTO_EXT_WORKSPACE.pin().destroy_manager(&this.self_.get());
        });

        let t = this.clone();
        s.resource.set_commit(move |_| {
            let this = t.pin();
            for workspace in PROTO_EXT_WORKSPACE.pin().workspace_refs() {
                let Some(workspace) = workspace.try_pin() else {
                    continue;
                };
                if workspace.manager == this.self_.get() {
                    workspace.commit();
                }
            }
        });

        s
    }

    /// Initialises the object state.
    pub fn init(&self, self_: Wp<ExtWorkspaceManagerResource>) {
        if !self.good() {
            return;
        }

        self.self_.set(self_);

        for m in monitor_state().monitors() {
            self.on_monitor_created(&m);
        }

        for w in workspace_state().workspaces() {
            self.on_workspace_created(&w.lock());
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid()
    }

    /// Schedules the done.
    pub fn schedule_done(&self) {
        if self.done_scheduled.get() {
            return;
        }

        self.done_scheduled.set(true);
        let self_ = self.self_.get();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let Some(this) = self_.try_pin() else {
                return;
            };
            if !this.resource.valid() {
                return;
            }

            this.done_scheduled.set(false);
            this.resource.send_done();
        });
    }

    /// Finds the group.
    pub fn find_group(&self, monitor: &MonitorWp) -> Wp<ExtWorkspaceGroupResource> {
        PROTO_EXT_WORKSPACE
            .pin()
            .groups
            .borrow()
            .iter()
            .find(|resource| resource.manager.points_to(self) && resource.monitor == *monitor)
            .map(|resource| resource.downgrade())
            .unwrap_or_default()
    }

    /// Sends the group to workspaces event.
    pub fn send_group_to_workspaces(&self, group: &Wp<ExtWorkspaceGroupResource>) {
        let group_monitor = group.pin().monitor.clone();
        for workspace in PROTO_EXT_WORKSPACE.pin().workspace_refs() {
            let Some(workspace) = workspace.try_pin() else {
                continue;
            };
            if workspace.manager == self.self_.get()
                && workspace.workspace.valid()
                && workspace.workspace.pin().monitor.get() == group_monitor
            {
                workspace.send_group();
            }
        }
    }

    /// Sends the coordinates of the workspace group of `monitor`; callers pass `excluded` as a null `Wp` to exclude no workspace resource.
    pub fn send_coordinates_for_group(
        &self,
        monitor: &MonitorWp,
        excluded: &Wp<ExtWorkspaceResource>,
    ) {
        if !monitor.valid() {
            return;
        }

        let self_ = self.self_.get();
        let in_group = |resource: &Up<ExtWorkspaceResource>| {
            *resource != *excluded
                && resource.manager == self_
                && resource.workspace.valid()
                && resource.workspace.pin().monitor.get() == *monitor
        };
        let numbered = PROTO_EXT_WORKSPACE
            .pin()
            .workspaces
            .borrow()
            .iter()
            .all(|resource| {
                if !in_group(resource) {
                    return true;
                }
                matches!(resource.workspace.pin().id(), WorkspaceId::Numbered(_))
            });

        let in_group_refs: Vec<Wp<ExtWorkspaceResource>> = PROTO_EXT_WORKSPACE
            .pin()
            .workspaces
            .borrow()
            .iter()
            .filter(|resource| in_group(resource))
            .map(|resource| resource.downgrade())
            .collect();
        for resource in in_group_refs {
            if let Some(resource) = resource.try_pin() {
                resource.send_coordinates(numbered);
            }
        }

        self.schedule_done();
    }

    /// Handles monitor created.
    pub fn on_monitor_created(&self, monitor: &MonitorSp) {
        let self_ = self.self_.get();
        let group = make_unique_cyclic(|this| {
            ExtWorkspaceGroupResource::new(
                this,
                self_,
                ext_workspace::ExtWorkspaceGroupHandleV1::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                monitor.downgrade(),
            )
        });
        let group_ref = group.downgrade();
        PROTO_EXT_WORKSPACE.pin().groups.push(group);
        group_ref.pin().send_to_workspaces();

        if !group_ref.pin().good() {
            log!(Err, "Couldn't create a workspace group object");
            self.resource.client().post_no_memory();
            return;
        }

        self.schedule_done();
    }

    /// Handles workspace created.
    pub fn on_workspace_created(&self, workspace: &WorkspaceSp) {
        let self_ = self.self_.get();
        let ws = make_unique_cyclic(|this| {
            ExtWorkspaceResource::new(
                this,
                self_,
                ext_workspace::ExtWorkspaceHandleV1::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                workspace.downgrade(),
            )
        });
        let ws_ref = ws.downgrade();
        PROTO_EXT_WORKSPACE.pin().workspaces.push(ws);

        if !ws_ref.pin().good() {
            log!(Err, "Couldn't create a workspace object");
            self.resource.client().post_no_memory();
            return;
        }

        self.send_coordinates_for_group(&workspace.monitor.get(), &Wp::null());
    }
}

/// The ext workspace protocol: its global and bound objects.
pub struct ExtWorkspaceProtocol {
    self_: Wp<ExtWorkspaceProtocol>,
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Up<ExtWorkspaceManagerResource>>>,
    groups: Mut<Vec<Up<ExtWorkspaceGroupResource>>>,
    workspaces: Mut<Vec<Up<ExtWorkspaceResource>>>,
    /// The bus listeners of the protocol constructor.
    bus_listeners: Mut<Vec<ListenerHandle>>,
    /// Whether a deferred urgency refresh is queued.
    urgent_refresh_scheduled: Mut<bool>,
}

impl Object for ExtWorkspaceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ExtWorkspaceProtocol: dyn IWaylandProtocol);

impl ExtWorkspaceProtocol {
    /// Creates the ext workspace protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ExtWorkspaceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ExtWorkspaceProtocol {
        let s = ExtWorkspaceProtocol {
            self_: this.clone(),
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            groups: Mut::new(Vec::new()),
            workspaces: Mut::new(Vec::new()),
            bus_listeners: Mut::new(Vec::new()),
            urgent_refresh_scheduled: Mut::new(false),
        };

        let t = this.clone();
        s.bus_listeners.push(
            bus()
                .events
                .workspace
                .created_early
                .listen(move |workspace| {
                    let Some(this) = t.try_pin() else {
                        return;
                    };
                    for m in this.manager_refs() {
                        if let Some(m) = m.try_pin() {
                            m.on_workspace_created(&workspace.lock());
                        }
                    }
                }),
        );

        let t = this.clone();
        s.bus_listeners
            .push(bus().events.monitor.added.listen(move |monitor| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                for m in this.manager_refs() {
                    if let Some(m) = m.try_pin() {
                        m.on_monitor_created(monitor);
                    }
                }
            }));

        // Urgency of a workspace follows its windows: a window is marked urgent, loses the hint on focus, appears,
        // moves to another workspace or goes away. Each of these pushes the state of the workspaces whose flag changed.
        let t = this.clone();
        s.bus_listeners
            .push(bus().events.window.urgent.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.refresh_urgent();
                }
            }));

        // the focus handler clears the hint before it emits this
        let t = this.clone();
        s.bus_listeners
            .push(bus().events.window.active.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.refresh_urgent();
                }
            }));

        let t = this.clone();
        s.bus_listeners
            .push(bus().events.window.open.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.refresh_urgent();
                }
            }));

        // emitted after the window changed its workspace
        let t = this.clone();
        s.bus_listeners
            .push(bus().events.window.move_to_workspace.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.refresh_urgent();
                }
            }));

        // emitted while the window is still mapped, so the refresh waits for the unmap to finish
        let t = this.clone();
        s.bus_listeners
            .push(bus().events.window.close.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.schedule_urgent_refresh();
                }
            }));

        s
    }

    /// Pushes the state of every workspace object whose urgent flag changed.
    fn refresh_urgent(&self) {
        for w in self.workspace_refs() {
            if let Some(w) = w.try_pin() {
                w.refresh_urgent();
            }
        }
    }

    /// Queues `refresh_urgent` for the next loop iteration (once for any number of requests).
    fn schedule_urgent_refresh(&self) {
        if self.urgent_refresh_scheduled.get() {
            return;
        }

        self.urgent_refresh_scheduled.set(true);
        let self_ = self.self_.clone();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let Some(this) = self_.try_pin() else {
                return;
            };
            this.urgent_refresh_scheduled.set(false);
            this.refresh_urgent();
        });
    }

    /// The managers, as `Wp`s taken before a loop that calls out.
    fn manager_refs(&self) -> Vec<Wp<ExtWorkspaceManagerResource>> {
        self.managers
            .borrow()
            .iter()
            .map(|m| m.downgrade())
            .collect()
    }

    /// The workspace objects, as `Wp`s taken before a loop that calls out.
    fn workspace_refs(&self) -> Vec<Wp<ExtWorkspaceResource>> {
        self.workspaces
            .borrow()
            .iter()
            .map(|w| w.downgrade())
            .collect()
    }

    /// Returns the workspace from handle.
    pub fn workspace_from_handle(&self, res: &Resource) -> WorkspaceSp {
        for h in self.workspace_refs() {
            let Some(h) = h.try_pin() else {
                continue;
            };
            if h.resource().as_ref() == Some(res) {
                return h.workspace();
            }
        }

        WorkspaceSp::null()
    }

    /// Destroys the manager.
    pub fn destroy_manager(&self, manager: &Wp<ExtWorkspaceManagerResource>) {
        PROTO_EXT_WORKSPACE
            .pin()
            .managers
            .erase_if(|resource| *resource == *manager);
    }

    /// Destroys the group.
    pub fn destroy_group(&self, group: &Wp<ExtWorkspaceGroupResource>) {
        self.groups.erase_if(|resource| *resource == *group);
    }

    /// Destroys the workspace.
    pub fn destroy_workspace(&self, workspace: &Wp<ExtWorkspaceResource>) {
        self.workspaces.erase_if(|resource| *resource == *workspace);
    }
}

impl IWaylandProtocol for ExtWorkspaceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let manager = make_unique_cyclic(|this| {
            ExtWorkspaceManagerResource::new(
                this,
                ext_workspace::ExtWorkspaceManagerV1::new(client, ver, id),
            )
        });
        let manager_ref = manager.downgrade();
        self.managers.push(manager);
        manager_ref.pin().init(manager_ref.clone());

        if !manager_ref.pin().good() {
            log!(Err, "Couldn't create a workspace manager");
            client.post_no_memory();
        }
    }
}

global!(
    /// The process-wide `ExtWorkspaceProtocol` instance.
    pub static PROTO_EXT_WORKSPACE: ExtWorkspaceProtocol
);
