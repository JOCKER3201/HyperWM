// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// TODO: this protocol is not made for systems with multiple DRM nodes (e.g. multigpu)
//
// Notes:
// - The protocols by DRM device name are the thread-local map behind `proto_lease(|map| ...)`; every lookup clones the protocol out of the closure, which never calls out.
// - Every resource class is built with `make_shared_cyclic` because its handlers capture the object; `self_` holds that `Wp`. `DrmLeaseResource` releases its lease in its `Object::destructor`.
// - `destroy_resource_device`, `_connector`, `_request` and `_lease` remove one kind of resource each.
// - Allocation never fails, so there are no out-of-memory checks after creating a resource.
// - A null connector is rejected by the core before the handler runs (the connector argument is not nullable in drm-lease-v1.xml), so the handler has no null check.
// - The backend and output are downcast with a checked `reinterpret_pointer_cast`; the lease fd sent to the client is then closed through an `OwnedFd`.

use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};

use hyperwm_backend::backend::backend::{BackendType, IBackendImplementation};
use hyperwm_backend::backend::drm::{DrmBackend, DrmLease, DrmOutput};
use hyperwm_backend::output::output::IOutput;
use hyperwm_protocols::drm_lease_v1;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic, reinterpret_pointer_cast};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::log;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

thread_local! {
    static LEASE: RefCell<HashMap<String, Sp<DrmLeaseProtocol>>> = RefCell::new(HashMap::new());
}

/// The lease protocols (one per DRM device, by name): runs `f` on the map
/// (never call out from `f`).
pub fn proto_lease<R>(f: impl FnOnce(&mut HashMap<String, Sp<DrmLeaseProtocol>>) -> R) -> R {
    LEASE.with(|l| f(&mut l.borrow_mut()))
}

/// The protocol of a device, if any.
fn lease_named(name: &str) -> Sp<DrmLeaseProtocol> {
    proto_lease(|map| map.get(name).cloned()).unwrap_or_default()
}

/// Wraps a raw descriptor in a `FileDescriptor` (-1: invalid).
fn owned_fd(fd: i32) -> FileDescriptor {
    if fd < 0 {
        return FileDescriptor::default();
    }
    // SAFETY: the backend hands over a descriptor it opened for the caller.
    FileDescriptor::from(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Returns the lease for parent.
fn lease_for_parent(parent: &Wp<DrmLeaseDeviceResource>) -> Sp<DrmLeaseProtocol> {
    let parent = parent.lock();
    if !parent.valid() {
        return Sp::null();
    }

    lease_named(&parent.device_name)
}

/// The signal listeners of the DRM lease resource.
#[derive(Default)]
pub struct DrmLeaseResourceListeners {
    pub destroy_lease: ListenerHandle,
}

/// The DRM lease resource.
pub struct DrmLeaseResource {
    pub parent: Mut<Wp<DrmLeaseDeviceResource>>,
    pub requested: Mut<Vec<Wp<DrmLeaseConnectorResource>>>,
    pub lease: Mut<Sp<DrmLease>>,
    pub listeners: Mut<DrmLeaseResourceListeners>,
    pub(crate) resource: Sp<drm_lease_v1::WpDrmLeaseV1>,
}

impl DrmLeaseResource {
    /// Creates the lease resource for a request; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<DrmLeaseResource>,
        resource: Sp<drm_lease_v1::WpDrmLeaseV1>,
        request: Sp<DrmLeaseRequestResource>,
    ) -> DrmLeaseResource {
        let s = DrmLeaseResource {
            parent: Mut::new(Wp::null()),
            requested: Mut::new(Vec::new()),
            lease: Mut::new(Sp::null()),
            listeners: Mut::new(DrmLeaseResourceListeners::default()),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.parent.set(request.parent.get());
        s.requested.set(request.requested.get());

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_for_parent(&this.parent.get());
            if lease.valid() {
                lease.destroy_resource_lease(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_for_parent(&this.parent.get());
            if lease.valid() {
                lease.destroy_resource_lease(&this);
            }
        });

        for m in s.requested.get() {
            let m = m.pin();
            let monitor = m.monitor.get().lock();
            if !monitor.valid() || monitor.is_being_leased.get() {
                log!(
                    Err,
                    "Rejecting lease: no monitor or monitor is being leased for {}",
                    if monitor.valid() {
                        monitor.name.get()
                    } else {
                        "null".to_owned()
                    }
                );
                s.resource.send_finished();
                return s;
            }
        }

        // grant the lease if it is seemingly valid

        log!(Debug, "Leasing outputs: {}", {
            let mut roll = String::new();
            for o in s.requested.get() {
                roll += &format!("{} ", o.pin().monitor.pin().name.get());
            }
            roll
        });

        let mut outputs: Vec<Sp<dyn IOutput>> = Vec::with_capacity(s.requested.len());

        for m in s.requested.get() {
            outputs.push(m.pin().monitor.pin().output.get());
        }

        let backend_lease = DrmLease::create(outputs);
        if !backend_lease.valid() {
            log!(Err, "Rejecting lease: backend failed to alloc a lease");
            s.resource.send_finished();
            return s;
        }

        s.lease.set(backend_lease);

        for m in s.requested.get() {
            m.pin().monitor.pin().is_being_leased.set(true);
        }

        let t = this.clone();
        let fd = s.lease.pin().lease_fd.get();
        let listener = s.lease.pin().events.destroy.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            for m in this.requested.get() {
                if let Some(m) = m.try_pin()
                    && let Some(monitor) = m.monitor.get().try_pin()
                {
                    monitor.is_being_leased.set(false);
                }
            }

            this.resource.send_finished();
            log!(Debug, "Revoking lease for fd {}", fd);
        });
        s.listeners.borrow_mut().destroy_lease = listener;

        let lease_fd = s.lease.pin().lease_fd.get();
        log!(Debug, "Granting lease, sending fd {}", lease_fd);

        if lease_fd >= 0 {
            // SAFETY: the lease fd is open (`drmModeCreateLease` returned it) and owned here; it is closed after sending.
            let owned = unsafe { OwnedFd::from_raw_fd(lease_fd) };
            s.resource.send_lease_fd(std::os::fd::AsFd::as_fd(&owned));
            drop(owned);
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

impl Object for DrmLeaseResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        // destroy in this order to ensure listener gets called
        self.lease.reset();
        let old = std::mem::take(&mut self.listeners.borrow_mut().destroy_lease);
        drop(old);
    }
}
hyperwm_utils::impl_castable!(DrmLeaseResource);

/// The DRM lease request resource.
pub struct DrmLeaseRequestResource {
    pub parent: Mut<Wp<DrmLeaseDeviceResource>>,
    pub self_: Mut<Wp<DrmLeaseRequestResource>>,
    pub requested: Mut<Vec<Wp<DrmLeaseConnectorResource>>>,
    pub(crate) resource: Sp<drm_lease_v1::WpDrmLeaseRequestV1>,
}

impl Object for DrmLeaseRequestResource {}
hyperwm_utils::impl_castable!(DrmLeaseRequestResource);

impl DrmLeaseRequestResource {
    /// Creates the request resource for a device; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<DrmLeaseRequestResource>,
        parent: Wp<DrmLeaseDeviceResource>,
        resource: Sp<drm_lease_v1::WpDrmLeaseRequestV1>,
    ) -> DrmLeaseRequestResource {
        let s = DrmLeaseRequestResource {
            parent: Mut::new(parent),
            self_: Mut::new(Wp::null()),
            requested: Mut::new(Vec::new()),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_for_parent(&this.parent.get());
            if lease.valid() {
                lease.destroy_resource_request(&this);
            }
        });

        let t = this.clone();
        s.resource.set_request_connector(move |_r, conn| {
            let this = t.pin();
            let connector = DrmLeaseConnectorResource::from_resource(conn);

            if this.requested.any(|r| *r == connector) {
                this.resource.error(
                    drm_lease_v1::WpDrmLeaseRequestV1Error::DUPLICATE_CONNECTOR,
                    "Connector already requested",
                );
                return;
            }

            let lease = lease_for_parent(&this.parent.get());
            if !lease.valid() {
                this.resource.error(
                    drm_lease_v1::WpDrmLeaseRequestV1Error::WRONG_DEVICE,
                    "Lease device no longer available",
                );
                return;
            }

            if !lease.connectors.any(|c| *c == connector) {
                this.resource.error(
                    drm_lease_v1::WpDrmLeaseRequestV1Error::WRONG_DEVICE,
                    "Connector requested for wrong device",
                );
                return;
            }

            this.requested.push(connector.downgrade());
        });

        let t = this.clone();
        s.resource.set_submit(move |_r, id| {
            let this = t.pin();
            if this.requested.is_empty() {
                this.resource.error(
                    drm_lease_v1::WpDrmLeaseRequestV1Error::EMPTY_LEASE,
                    "No connectors added",
                );
                return;
            }

            let lease = lease_for_parent(&this.parent.get());
            if !lease.valid() {
                this.resource.error(
                    drm_lease_v1::WpDrmLeaseRequestV1Error::WRONG_DEVICE,
                    "Lease device no longer available",
                );
                return;
            }

            let request = this.self_.lock();
            let resource = make_shared_cyclic(|r| {
                DrmLeaseResource::new(
                    r,
                    drm_lease_v1::WpDrmLeaseV1::new(
                        &this.resource.client(),
                        this.resource.version(),
                        id,
                    ),
                    request.clone(),
                )
            });

            lease.leases.push(resource);

            // per protocol, after submit, this is dead.
            lease.destroy_resource_request(&this);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signal listeners of the DRM lease connector resource.
#[derive(Default)]
pub struct DrmLeaseConnectorResourceListeners {
    pub destroy_monitor: ListenerHandle,
}

/// The DRM lease connector resource.
pub struct DrmLeaseConnectorResource {
    pub self_: Mut<Wp<DrmLeaseConnectorResource>>,
    pub parent: Mut<Wp<DrmLeaseDeviceResource>>,
    pub monitor: Mut<MonitorWp>,
    pub dead: Mut<bool>,
    pub(crate) resource: Sp<drm_lease_v1::WpDrmLeaseConnectorV1>,
    pub(crate) listeners: Mut<DrmLeaseConnectorResourceListeners>,
}

impl Object for DrmLeaseConnectorResource {}
hyperwm_utils::impl_castable!(DrmLeaseConnectorResource);

impl DrmLeaseConnectorResource {
    /// Creates the connector resource for a device and monitor; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<DrmLeaseConnectorResource>,
        parent: Wp<DrmLeaseDeviceResource>,
        resource: Sp<drm_lease_v1::WpDrmLeaseConnectorV1>,
        monitor: MonitorSp,
    ) -> DrmLeaseConnectorResource {
        let s = DrmLeaseConnectorResource {
            self_: Mut::new(Wp::null()),
            parent: Mut::new(parent),
            monitor: Mut::new(monitor.downgrade()),
            dead: Mut::new(false),
            resource,
            listeners: Mut::new(DrmLeaseConnectorResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_for_parent(&this.parent.get());
            if lease.valid() {
                lease.destroy_resource_connector(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_for_parent(&this.parent.get());
            if lease.valid() {
                lease.destroy_resource_connector(&this);
            }
        });

        s.resource.set_data(this.clone());

        let t = this.clone();
        let listener = crate::event::event_bus::bus()
            .events
            .monitor
            .destroy_mon
            .listen(move |m| {
                let this = t.pin();
                if *m != this.monitor.get() {
                    return;
                }
                this.resource.send_withdrawn();
                this.dead.set(true);
            });
        s.listeners.borrow_mut().destroy_monitor = listener;

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<DrmLeaseConnectorResource> {
        let data = drm_lease_v1::WpDrmLeaseConnectorV1::from_resource(res)
            .data::<Wp<DrmLeaseConnectorResource>>();
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the data event.
    pub fn send_data(&self) {
        let monitor = self.monitor.get().pin();
        self.resource.send_name(&monitor.name.get());
        self.resource.send_description(&monitor.description.get());

        let drm_output = reinterpret_pointer_cast::<DrmOutput, _>(&monitor.output.get());
        self.resource
            .send_connector_id(drm_output.get_connector_id() as u32);

        self.resource.send_done();
    }
}

/// The DRM lease device resource.
pub struct DrmLeaseDeviceResource {
    pub connectors_sent: Mut<Vec<Wp<DrmLeaseConnectorResource>>>,
    pub self_: Mut<Wp<DrmLeaseDeviceResource>>,
    pub device_name: String,
    pub(crate) resource: Sp<drm_lease_v1::WpDrmLeaseDeviceV1>,
}

impl Object for DrmLeaseDeviceResource {}
hyperwm_utils::impl_castable!(DrmLeaseDeviceResource);

impl DrmLeaseDeviceResource {
    /// Creates the device resource for the named DRM device; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<DrmLeaseDeviceResource>,
        device_name: String,
        resource: Sp<drm_lease_v1::WpDrmLeaseDeviceV1>,
    ) -> DrmLeaseDeviceResource {
        let s = DrmLeaseDeviceResource {
            connectors_sent: Mut::new(Vec::new()),
            self_: Mut::new(Wp::null()),
            device_name,
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_named(&this.device_name);
            if lease.valid() {
                lease.destroy_resource_device(&this);
            }
        });
        let t = this.clone();
        s.resource.set_release(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            let lease = lease_named(&this.device_name);
            if lease.valid() {
                lease.destroy_resource_device(&this);
            }
        });

        let t = this.clone();
        s.resource.set_create_lease_request(move |_r, id| {
            let this = t.pin();
            let resource = make_shared_cyclic(|r| {
                DrmLeaseRequestResource::new(
                    r,
                    this.self_.get(),
                    drm_lease_v1::WpDrmLeaseRequestV1::new(
                        &this.resource.client(),
                        this.resource.version(),
                        id,
                    ),
                )
            });

            resource.self_.set(resource.downgrade());

            lease_named(&this.device_name)
                .requests
                .push(resource.clone());

            log!(Debug, "New lease request {}", id);

            resource.parent.set(this.self_.get());
        });

        let lease = lease_named(&s.device_name);
        let fd = owned_fd(lease.backend.pin().get_non_master_fd());
        if !fd.is_valid() {
            log!(Err, "Failed to dup fd in lease");
            return s;
        }

        log!(Debug, "Sending DRMFD {} to new lease device", fd.get());
        // SAFETY: `fd` owns the open descriptor for the lifetime of the borrow.
        s.resource
            .send_drm_fd(unsafe { BorrowedFd::borrow_raw(fd.get()) });

        // `self_` is set only after this constructor, so the
        // connectors sent here get a null parent: their destroy requests find
        // no lease protocol and free nothing until the client goes.
        for m in lease.offered_outputs.get() {
            let m = m.lock();
            if m.valid() {
                s.send_connector(m);
            }
        }

        s.resource.send_done();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the connector event.
    pub fn send_connector(&self, monitor: MonitorSp) {
        if self.connectors_sent.any(|e| {
            e.try_pin()
                .is_some_and(|e| !e.dead.get() && e.monitor.get() == monitor)
        }) {
            return;
        }

        let resource = make_shared_cyclic(|r| {
            DrmLeaseConnectorResource::new(
                r,
                self.self_.get(),
                drm_lease_v1::WpDrmLeaseConnectorV1::new(
                    &self.resource.client(),
                    self.resource.version(),
                    0,
                ),
                monitor.clone(),
            )
        });

        resource.parent.set(self.self_.get());
        resource.self_.set(resource.downgrade());

        log!(Debug, "Sending new connector {}", monitor.name.get());

        self.connectors_sent.push(resource.downgrade());
        lease_named(&self.device_name)
            .connectors
            .push(resource.clone());

        self.resource.send_connector(&resource.resource);

        resource.send_data();
    }
}

/// The DRM lease protocol: its global and bound objects.
pub struct DrmLeaseProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<DrmLeaseDeviceResource>>>,
    pub(crate) connectors: Mut<Vec<Sp<DrmLeaseConnectorResource>>>,
    pub(crate) requests: Mut<Vec<Sp<DrmLeaseRequestResource>>>,
    pub(crate) leases: Mut<Vec<Sp<DrmLeaseResource>>>,
    pub(crate) device_name: Mut<String>,
    pub(crate) success: Mut<bool>,
    pub(crate) backend: Mut<Sp<DrmBackend>>,
    pub(crate) offered_outputs: Mut<Vec<MonitorWp>>,
}

impl Object for DrmLeaseProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(DrmLeaseProtocol: dyn IWaylandProtocol);

impl DrmLeaseProtocol {
    /// Creates the lease protocol for a DRM backend; built with `make_shared_cyclic(|this| DrmLeaseProtocol::new(this, iface, ver, name, backend))`.
    pub fn new(
        this: &Wp<DrmLeaseProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
        backend: Sp<dyn IBackendImplementation>,
    ) -> DrmLeaseProtocol {
        let s = DrmLeaseProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            connectors: Mut::new(Vec::new()),
            requests: Mut::new(Vec::new()),
            leases: Mut::new(Vec::new()),
            device_name: Mut::new(String::new()),
            success: Mut::new(false),
            backend: Mut::new(Sp::null()),
            offered_outputs: Mut::new(Vec::new()),
        };

        if backend.type_() != BackendType::Drm {
            return s;
        }

        s.backend.set(
            reinterpret_pointer_cast::<DrmBackend, _>(&backend)
                .self_
                .lock(),
        );
        s.device_name.set(s.backend.pin().gpu_name.get());

        let fd = owned_fd(s.backend.pin().get_non_master_fd());

        if !fd.is_valid() {
            log!(Err, "Failed to dup fd for drm node {}", s.device_name.get());
            return s;
        }

        s.success.set(true);
        s
    }

    /// Destroys the resource device.
    fn destroy_resource_device(&self, resource: &DrmLeaseDeviceResource) {
        self.managers.erase_if(|e| e.points_to(resource));
    }

    /// Destroys the resource connector.
    fn destroy_resource_connector(&self, resource: &DrmLeaseConnectorResource) {
        for m in self.managers.snapshot() {
            m.connectors_sent.erase_if(|e| {
                e.expired() || e.try_pin().is_some_and(|e| e.dead.get()) || e.points_to(resource)
            });
        }
        self.connectors.erase_if(|e| e.points_to(resource));
    }

    /// Destroys the resource request.
    fn destroy_resource_request(&self, resource: &DrmLeaseRequestResource) {
        self.requests.erase_if(|e| e.points_to(resource));
    }

    /// Destroys the resource lease.
    fn destroy_resource_lease(&self, resource: &DrmLeaseResource) {
        self.leases.erase_if(|e| e.points_to(resource));
    }

    /// Handles offer.
    pub fn offer(&self, monitor: MonitorSp) {
        self.offered_outputs.erase_if(|e| e.expired());
        if self.offered_outputs.any(|e| *e == monitor) {
            return;
        }

        let output = monitor.output.get();
        if output.get_backend().type_() != BackendType::Drm {
            return;
        }

        if output.get_backend() != self.backend.get() {
            log!(
                Err,
                "Monitor {} cannot be leased: lease is for a different device",
                monitor.name.get()
            );
            return;
        }

        self.offered_outputs.push(monitor.downgrade());

        for m in self.managers.snapshot() {
            m.send_connector(monitor.clone());
            m.resource.send_done();
        }
    }

    /// Returns the device name.
    pub fn get_device_name(&self) -> String {
        self.device_name.get()
    }

    /// Returns the backend.
    pub fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        hyperwm_utils::upcast!(self.backend.get(), dyn IBackendImplementation)
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.success.get()
    }
}

impl IWaylandProtocol for DrmLeaseProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            DrmLeaseDeviceResource::new(
                this,
                self.device_name.get(),
                drm_lease_v1::WpDrmLeaseDeviceV1::new(client, ver, id),
            )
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
