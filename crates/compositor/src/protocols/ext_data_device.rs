// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The resources are built with `make_shared_cyclic` because their handlers capture the object; `set_data` stores a `Wp<ExtDataSource>`. `destroy_resource_manager`, `_device`, `_source` and `_offer` remove one kind of resource each.
// - The data members shared by all data sources are `DataSourceBase` (field `base`).
// - Client handles are `Option<Client>` (compared by identity).
// - A request fd arrives as `OwnedFd` and is wrapped in a `FileDescriptor`; an event fd is sent from a `BorrowedFd` of it, and an invalid one is not sent (libwayland cannot dup it and drops the event).

use std::os::fd::{BorrowedFd, OwnedFd};

use hyperwm_protocols::ext_data_control_v1 as data_control;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::log;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::types::data_device::{DataSourceBase, IDataSource};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The ext data offer.
pub struct ExtDataOffer {
    /// The dead.
    pub dead: Mut<bool>,
    /// The primary.
    pub primary: Mut<bool>,

    /// The source.
    pub source: Mut<Wp<dyn IDataSource>>,

    resource: Sp<data_control::ExtDataControlOfferV1>,
}

impl Object for ExtDataOffer {}
hyperwm_utils::impl_castable!(ExtDataOffer);

impl ExtDataOffer {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtDataOffer>,
        resource: Sp<data_control::ExtDataControlOfferV1>,
        source: Sp<dyn IDataSource>,
    ) -> ExtDataOffer {
        let s = ExtDataOffer {
            dead: Mut::new(false),
            primary: Mut::new(false),
            source: Mut::new(source.downgrade()),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_DATA_DEVICE.pin().destroy_resource_offer(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_DATA_DEVICE.pin().destroy_resource_offer(&this);
            }
        });

        let t = this.clone();
        s.resource.set_receive(move |_r, mime, fd: OwnedFd| {
            let this = t.pin();
            let send_fd = FileDescriptor::from(fd);
            let source = this.source.get();
            if !source.valid() {
                log!(Warn, "Possible bug: Receive on an offer w/o a source");
                return;
            }

            if this.dead.get() {
                log!(Warn, "Possible bug: Receive on an offer that's dead");
                return;
            }

            log!(
                Debug,
                "Offer {:x} asks to send data from source {:x}",
                t.addr(),
                source.addr()
            );

            source.pin().send(mime, send_fd);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the data event.
    pub fn send_data(&self) {
        let source = self.source.get();
        let Some(source) = source.try_pin() else {
            return;
        };

        for m in source.mimes() {
            self.resource.send_offer(&m);
        }
    }
}

/// The ext data source.
pub struct ExtDataSource {
    pub(crate) base: DataSourceBase,

    /// The mime types.
    pub mime_types: Mut<Vec<String>>,
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<ExtDataSource>>,
    /// The device.
    pub device: Mut<Wp<ExtDataDevice>>,

    resource: Sp<data_control::ExtDataControlSourceV1>,
}

impl Object for ExtDataSource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.base.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(ExtDataSource: dyn IDataSource);

impl ExtDataSource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtDataSource>,
        resource: Sp<data_control::ExtDataControlSourceV1>,
        device: Sp<ExtDataDevice>,
    ) -> ExtDataSource {
        let s = ExtDataSource {
            base: DataSourceBase::default(),
            mime_types: Mut::new(Vec::new()),
            self_: Mut::new(Wp::null()),
            device: Mut::new(device.downgrade()),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.base.events.destroy.emit(());
            PROTO_EXT_DATA_DEVICE.pin().destroy_resource_source(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.base.events.destroy.emit(());
            PROTO_EXT_DATA_DEVICE.pin().destroy_resource_source(&this);
        });

        let t = this.clone();
        s.resource
            .set_offer(move |_r, mime| t.pin().mime_types.push(mime.to_owned()));

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<ExtDataSource> {
        let source = data_control::ExtDataControlSourceV1::from_resource(res);
        if source.is_null() {
            return Sp::null();
        }
        match source.data::<Wp<ExtDataSource>>() {
            Some(data) => match data.try_pin() {
                Some(data) => data.self_.lock(),
                None => Sp::null(),
            },
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

impl IDataSource for ExtDataSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }

    fn mimes(&self) -> Vec<String> {
        self.mime_types.get()
    }

    fn send(&self, mime: &str, fd: FileDescriptor) {
        if !self.mime_types.any(|m| m == mime) {
            log!(
                Err,
                "Compositor/App bug: ExtDataSource::send with non-existent mime"
            );
            return;
        }

        if !fd.is_valid() {
            log!(Err, "ExtDataSource::send: invalid fd");
            return;
        }
        // SAFETY: `fd` is a valid descriptor owned by this function until it returns.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd.get()) };
        self.resource.send_send(mime, borrowed);
    }

    fn accepted(&self, mime: &str) {
        if !self.mime_types.any(|m| m == mime) {
            log!(
                Err,
                "Compositor/App bug: ExtDataSource::accepted with non-existent mime"
            );
        }

        // ext has no accepted
    }

    fn cancelled(&self) {
        self.resource.send_cancelled();
    }

    fn error(&self, code: u32, msg: &str) {
        self.resource.error(code, msg);
    }
}

/// The ext data device.
pub struct ExtDataDevice {
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<ExtDataDevice>>,

    resource: Sp<data_control::ExtDataControlDeviceV1>,
    client: Mut<Option<Client>>,
}

impl Object for ExtDataDevice {}
hyperwm_utils::impl_castable!(ExtDataDevice);

impl ExtDataDevice {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtDataDevice>,
        resource: Sp<data_control::ExtDataControlDeviceV1>,
    ) -> ExtDataDevice {
        let s = ExtDataDevice {
            self_: Mut::new(Wp::null()),
            resource,
            client: Mut::new(None),
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_DATA_DEVICE.pin().destroy_resource_device(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_DATA_DEVICE.pin().destroy_resource_device(&this);
            }
        });

        s.resource.set_set_selection(|_r, source_r| {
            let source = match source_r {
                Some(source_r) => ExtDataSource::from_resource(source_r),
                None => Sp::null(),
            };
            if source.is_null() {
                log!(Debug, "ext reset selection received");
                G_SEAT_MANAGER.pin().set_current_selection(Sp::null());
                return;
            }

            if source.valid() && source.used() {
                log!(
                    Warn,
                    "setSelection on a used resource. By protocol, this is a violation, but firefox et al insist on doing this."
                );
            }

            source.mark_used();

            log!(
                Debug,
                "ext manager requests selection to {:x}",
                source.addr()
            );
            G_SEAT_MANAGER
                .pin()
                .set_current_selection(upcast!(source, dyn IDataSource));
        });

        s.resource.set_set_primary_selection(|_r, source_r| {
            let source = match source_r {
                Some(source_r) => ExtDataSource::from_resource(source_r),
                None => Sp::null(),
            };
            if source.is_null() {
                log!(Debug, "ext reset primary selection received");
                G_SEAT_MANAGER.pin().set_current_primary_selection(Sp::null());
                return;
            }

            if source.valid() && source.used() {
                log!(
                    Warn,
                    "setSelection on a used resource. By protocol, this is a violation, but firefox et al insist on doing this."
                );
            }

            source.mark_used();

            log!(
                Debug,
                "ext manager requests primary selection to {:x}",
                source.addr()
            );
            G_SEAT_MANAGER
                .pin()
                .set_current_primary_selection(upcast!(source, dyn IDataSource));
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// Sends the initial selections event.
    pub fn send_initial_selections(&self) {
        let seat_manager = G_SEAT_MANAGER.pin();
        let current = seat_manager.selection.borrow().current_selection.lock();
        PROTO_EXT_DATA_DEVICE
            .pin()
            .send_selection_to_device(self.self_.lock(), current, false);
        let current_primary = seat_manager
            .selection
            .borrow()
            .current_primary_selection
            .lock();
        PROTO_EXT_DATA_DEVICE.pin().send_selection_to_device(
            self.self_.lock(),
            current_primary,
            true,
        );
    }

    /// Sends the data offer event.
    pub fn send_data_offer(&self, offer: Sp<ExtDataOffer>) {
        self.resource.send_data_offer(&offer.resource);
    }

    /// Sends the selection event.
    pub fn send_selection(&self, selection: Sp<ExtDataOffer>) {
        self.resource.send_selection(Some(&selection.resource));
    }

    /// Sends the primary selection event.
    pub fn send_primary_selection(&self, selection: Sp<ExtDataOffer>) {
        self.resource
            .send_primary_selection(Some(&selection.resource));
    }
}

/// The ext data control manager resource.
pub struct ExtDataControlManagerResource {
    /// The device.
    pub device: Mut<Wp<ExtDataDevice>>,
    /// The sources.
    pub sources: Mut<Vec<Wp<ExtDataSource>>>,

    resource: Sp<data_control::ExtDataControlManagerV1>,
}

impl Object for ExtDataControlManagerResource {}
hyperwm_utils::impl_castable!(ExtDataControlManagerResource);

impl ExtDataControlManagerResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ExtDataControlManagerResource>,
        resource: Sp<data_control::ExtDataControlManagerV1>,
    ) -> ExtDataControlManagerResource {
        let s = ExtDataControlManagerResource {
            device: Mut::new(Wp::null()),
            sources: Mut::new(Vec::new()),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_DATA_DEVICE.pin().destroy_resource_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_EXT_DATA_DEVICE.pin().destroy_resource_manager(&this);
            }
        });

        let t = this.clone();
        s.resource.set_get_data_device(move |r, id, _seat| {
            let this = t.pin();
            let resource = make_shared_cyclic(|dev| {
                ExtDataDevice::new(
                    dev,
                    data_control::ExtDataControlDeviceV1::new(&r.client(), r.version(), id),
                )
            });
            PROTO_EXT_DATA_DEVICE.pin().devices.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                PROTO_EXT_DATA_DEVICE.pin().devices.pop();
                return;
            }

            resource.self_.set(resource.downgrade());
            this.device.set(resource.downgrade());

            for s in this.sources.snapshot() {
                let Some(s) = s.try_pin() else {
                    continue;
                };
                s.device.set(resource.downgrade());
            }

            resource.send_initial_selections();

            log!(Debug, "New ext data device bound at {:x}", resource.addr());
        });

        let t = this.clone();
        s.resource.set_create_data_source(move |r, id| {
            let this = t.pin();
            this.sources.erase_if(|e| e.expired());

            let device = this.device.lock();
            let resource = make_shared_cyclic(|src| {
                ExtDataSource::new(
                    src,
                    data_control::ExtDataControlSourceV1::new(&r.client(), r.version(), id),
                    device,
                )
            });
            PROTO_EXT_DATA_DEVICE.pin().sources.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                PROTO_EXT_DATA_DEVICE.pin().sources.pop();
                return;
            }

            if !this.device.valid() {
                log!(Warn, "New data source before a device was created");
            }

            resource.self_.set(resource.downgrade());

            this.sources.push(resource.downgrade());

            log!(Debug, "New ext data source bound at {:x}", resource.addr());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The ext data device protocol: its global and bound objects.
pub struct ExtDataDeviceProtocol {
    pub(crate) base: WaylandProtocolBase,

    managers: Mut<Vec<Sp<ExtDataControlManagerResource>>>,
    sources: Mut<Vec<Sp<ExtDataSource>>>,
    devices: Mut<Vec<Sp<ExtDataDevice>>>,
    offers: Mut<Vec<Sp<ExtDataOffer>>>,
}

impl Object for ExtDataDeviceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ExtDataDeviceProtocol: dyn IWaylandProtocol);

impl ExtDataDeviceProtocol {
    /// Creates the ext data device protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ExtDataDeviceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ExtDataDeviceProtocol {
        ExtDataDeviceProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            sources: Mut::new(Vec::new()),
            devices: Mut::new(Vec::new()),
            offers: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &ExtDataControlManagerResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource source.
    fn destroy_resource_source(&self, resource: &ExtDataSource) {
        self.sources.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource device.
    fn destroy_resource_device(&self, resource: &ExtDataDevice) {
        self.devices.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource offer.
    fn destroy_resource_offer(&self, resource: &ExtDataOffer) {
        self.offers.erase_if(|other| other.points_to(resource));
    }

    /// Sends the selection to device event.
    fn send_selection_to_device(
        &self,
        dev: Sp<ExtDataDevice>,
        sel: Sp<dyn IDataSource>,
        primary: bool,
    ) {
        if sel.is_null() {
            if primary {
                dev.resource.send_primary_selection_raw(None);
            } else {
                dev.resource.send_selection_raw(None);
            }
            return;
        }

        let offer = make_shared_cyclic(|this| {
            ExtDataOffer::new(
                this,
                data_control::ExtDataControlOfferV1::new(
                    &dev.resource.client(),
                    dev.resource.version(),
                    0,
                ),
                sel.clone(),
            )
        });
        self.offers.push(offer.clone());

        if !offer.good() {
            dev.resource.no_memory();
            self.offers.pop();
            return;
        }

        offer.primary.set(primary);

        log!(
            Debug,
            "New {}offer {:x} for data source {:x}",
            if primary { "primary " } else { " " },
            offer.addr(),
            sel.addr()
        );

        dev.send_data_offer(offer.clone());
        offer.send_data();
        if primary {
            dev.send_primary_selection(offer);
        } else {
            dev.send_selection(offer);
        }
    }

    /// Sets the selection.
    pub fn set_selection(&self, source: Sp<dyn IDataSource>, primary: bool) {
        for o in self.offers.snapshot() {
            if let Some(src) = o.source.get().try_pin()
                && src.has_dnd()
            {
                continue;
            }
            if o.primary.get() != primary {
                continue;
            }
            o.dead.set(true);
        }

        if source.is_null() {
            log!(
                Debug,
                "resetting {}selection",
                if primary { "primary " } else { " " }
            );

            for d in self.devices.snapshot() {
                self.send_selection_to_device(d, Sp::null(), primary);
            }

            return;
        }

        log!(
            Debug,
            "New {}selection for data source {:x}",
            if primary { "primary" } else { "" },
            source.addr()
        );

        for d in self.devices.snapshot() {
            self.send_selection_to_device(d, source.clone(), primary);
        }
    }

    /// Looks up the data device of a client; currently unused.
    #[allow(dead_code)]
    fn data_device_for_client(&self, c: Option<Client>) -> Sp<ExtDataDevice> {
        self.devices.find(|e| e.client() == c).unwrap_or_default()
    }
}

impl IWaylandProtocol for ExtDataDeviceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            ExtDataControlManagerResource::new(
                this,
                data_control::ExtDataControlManagerV1::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            self.managers.pop();
            return;
        }

        log!(
            Debug,
            "New ext_data_control_manager at {:x}",
            resource.addr()
        );
    }
}

global!(
    /// The process-wide `ExtDataDeviceProtocol` instance.
    pub static PROTO_EXT_DATA_DEVICE: ExtDataDeviceProtocol
);
