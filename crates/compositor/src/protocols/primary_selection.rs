// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The resources are built with `make_shared_cyclic` because their handlers capture the object; `set_data` stores a `Wp<PrimarySelectionSource>`. `destroy_resource_manager`, `_device`, `_source` and `_offer` remove one kind of resource each.
// - The data members shared by all data sources are `DataSourceBase` (field `base`).
// - Client handles are `Option<Client>` (compared by identity).
// - A request fd arrives as `OwnedFd` and is wrapped in a `FileDescriptor`; an event fd is sent from a `BorrowedFd` of it, and an invalid one is not sent (libwayland cannot dup it and drops the event).
// - Config values are read on each call (`ConfigValue::new`), as everywhere in the compositor.

use std::os::fd::{BorrowedFd, OwnedFd};

use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::primary_selection_unstable_v1 as primary_selection;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::config::config_value::ConfigValue;
use crate::log;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::types::data_device::{DataSourceBase, IDataSource};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The primary selection offer.
pub struct PrimarySelectionOffer {
    /// The dead.
    pub dead: Mut<bool>,

    /// The source.
    pub source: Mut<Wp<dyn IDataSource>>,

    resource: Sp<primary_selection::ZwpPrimarySelectionOfferV1>,
}

impl Object for PrimarySelectionOffer {}
hyperwm_utils::impl_castable!(PrimarySelectionOffer);

impl PrimarySelectionOffer {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PrimarySelectionOffer>,
        resource: Sp<primary_selection::ZwpPrimarySelectionOfferV1>,
        source: Sp<dyn IDataSource>,
    ) -> PrimarySelectionOffer {
        let s = PrimarySelectionOffer {
            dead: Mut::new(false),
            source: Mut::new(source.downgrade()),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_PRIMARY_SELECTION.pin().destroy_resource_offer(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_PRIMARY_SELECTION.pin().destroy_resource_offer(&this);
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

/// The primary selection source.
pub struct PrimarySelectionSource {
    pub(crate) base: DataSourceBase,

    /// The mime types.
    pub mime_types: Mut<Vec<String>>,
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<PrimarySelectionSource>>,
    /// The device.
    pub device: Mut<Wp<PrimarySelectionDevice>>,

    resource: Sp<primary_selection::ZwpPrimarySelectionSourceV1>,
}

impl Object for PrimarySelectionSource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.base.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(PrimarySelectionSource: dyn IDataSource);

impl PrimarySelectionSource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PrimarySelectionSource>,
        resource: Sp<primary_selection::ZwpPrimarySelectionSourceV1>,
        device: Sp<PrimarySelectionDevice>,
    ) -> PrimarySelectionSource {
        let s = PrimarySelectionSource {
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
            PROTO_PRIMARY_SELECTION.pin().destroy_resource_source(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.base.events.destroy.emit(());
            PROTO_PRIMARY_SELECTION.pin().destroy_resource_source(&this);
        });

        let t = this.clone();
        s.resource
            .set_offer(move |_r, mime| t.pin().mime_types.push(mime.to_owned()));

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<PrimarySelectionSource> {
        let source = primary_selection::ZwpPrimarySelectionSourceV1::from_resource(res);
        if source.is_null() {
            return Sp::null();
        }
        match source.data::<Wp<PrimarySelectionSource>>() {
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

impl IDataSource for PrimarySelectionSource {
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
                "Compositor/App bug: PrimarySelectionSource::send with non-existent mime"
            );
            return;
        }

        if !fd.is_valid() {
            log!(Err, "PrimarySelectionSource::send: invalid fd");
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
                "Compositor/App bug: PrimarySelectionSource::accepted with non-existent mime"
            );
        }

        // primary sel has no accepted
    }

    fn cancelled(&self) {
        self.resource.send_cancelled();
    }

    fn error(&self, code: u32, msg: &str) {
        self.resource.error(code, msg);
    }
}

/// The primary selection device.
pub struct PrimarySelectionDevice {
    /// Weak handle to this object, used by handlers that outlive a borrow.
    pub self_: Mut<Wp<PrimarySelectionDevice>>,

    resource: Sp<primary_selection::ZwpPrimarySelectionDeviceV1>,
    client: Mut<Option<Client>>,
}

impl Object for PrimarySelectionDevice {}
hyperwm_utils::impl_castable!(PrimarySelectionDevice);

impl PrimarySelectionDevice {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PrimarySelectionDevice>,
        resource: Sp<primary_selection::ZwpPrimarySelectionDeviceV1>,
    ) -> PrimarySelectionDevice {
        let s = PrimarySelectionDevice {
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
                PROTO_PRIMARY_SELECTION.pin().destroy_resource_device(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_PRIMARY_SELECTION.pin().destroy_resource_device(&this);
            }
        });

        s.resource.set_set_selection(|_r, source_r, _serial| {
            let pprimarysel = ConfigValue::<Integer>::new("misc:middle_click_paste");

            if pprimarysel.get() == 0 {
                log!(Debug, "Ignoring primary selection: disabled in config");
                G_SEAT_MANAGER.pin().set_current_primary_selection(Sp::null());
                return;
            }

            let source = match source_r {
                Some(source_r) => PrimarySelectionSource::from_resource(source_r),
                None => Sp::null(),
            };
            if source.is_null() {
                log!(Debug, "wlr reset selection received");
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
                "wlr manager requests selection to {:x}",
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

    /// Sends the data offer event.
    pub fn send_data_offer(&self, offer: Sp<PrimarySelectionOffer>) {
        self.resource.send_data_offer(&offer.resource);
    }

    /// Sends the selection event.
    pub fn send_selection(&self, selection: Sp<PrimarySelectionOffer>) {
        if selection.is_null() {
            self.resource.send_selection_raw(None);
        } else {
            self.resource.send_selection(Some(&selection.resource));
        }
    }
}

/// The primary selection manager.
pub struct PrimarySelectionManager {
    /// The device.
    pub device: Mut<Wp<PrimarySelectionDevice>>,
    /// The sources.
    pub sources: Mut<Vec<Wp<PrimarySelectionSource>>>,

    resource: Sp<primary_selection::ZwpPrimarySelectionDeviceManagerV1>,
}

impl Object for PrimarySelectionManager {}
hyperwm_utils::impl_castable!(PrimarySelectionManager);

impl PrimarySelectionManager {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PrimarySelectionManager>,
        resource: Sp<primary_selection::ZwpPrimarySelectionDeviceManagerV1>,
    ) -> PrimarySelectionManager {
        let s = PrimarySelectionManager {
            device: Mut::new(Wp::null()),
            sources: Mut::new(Vec::new()),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_PRIMARY_SELECTION
                    .pin()
                    .destroy_resource_manager(&this);
            }
        });

        let t = this.clone();
        s.resource.set_get_device(move |r, id, _seat| {
            let this = t.pin();
            let resource = make_shared_cyclic(|dev| {
                PrimarySelectionDevice::new(
                    dev,
                    primary_selection::ZwpPrimarySelectionDeviceV1::new(
                        &r.client(),
                        r.version(),
                        id,
                    ),
                )
            });
            PROTO_PRIMARY_SELECTION.pin().devices.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                PROTO_PRIMARY_SELECTION.pin().devices.pop();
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

            log!(
                Debug,
                "New primary selection data device bound at {:x}",
                resource.addr()
            );
        });

        let t = this.clone();
        s.resource.set_create_source(move |r, id| {
            let this = t.pin();
            this.sources.erase_if(|e| e.expired());

            let device = this.device.lock();
            let resource = make_shared_cyclic(|src| {
                PrimarySelectionSource::new(
                    src,
                    primary_selection::ZwpPrimarySelectionSourceV1::new(
                        &r.client(),
                        r.version(),
                        id,
                    ),
                    device,
                )
            });
            PROTO_PRIMARY_SELECTION.pin().sources.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                PROTO_PRIMARY_SELECTION.pin().sources.pop();
                return;
            }

            if !this.device.valid() {
                log!(Warn, "New data source before a device was created");
            }

            resource.self_.set(resource.downgrade());

            this.sources.push(resource.downgrade());

            log!(
                Debug,
                "New primary selection data source bound at {:x}",
                resource.addr()
            );
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signal listeners of the primary selection protocol.
#[derive(Default)]
struct PrimarySelectionProtocolListeners {
    on_pointer_focus_change: ListenerHandle,
}

/// The primary selection protocol: its global and bound objects.
pub struct PrimarySelectionProtocol {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<PrimarySelectionProtocol>,

    managers: Mut<Vec<Sp<PrimarySelectionManager>>>,
    devices: Mut<Vec<Sp<PrimarySelectionDevice>>>,
    sources: Mut<Vec<Sp<PrimarySelectionSource>>>,
    offers: Mut<Vec<Sp<PrimarySelectionOffer>>>,

    listeners: Mut<PrimarySelectionProtocolListeners>,
}

impl Object for PrimarySelectionProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(PrimarySelectionProtocol: dyn IWaylandProtocol);

impl PrimarySelectionProtocol {
    /// Creates the primary selection protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<PrimarySelectionProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> PrimarySelectionProtocol {
        PrimarySelectionProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            managers: Mut::new(Vec::new()),
            devices: Mut::new(Vec::new()),
            sources: Mut::new(Vec::new()),
            offers: Mut::new(Vec::new()),
            listeners: Mut::new(PrimarySelectionProtocolListeners::default()),
        }
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &PrimarySelectionManager) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource source.
    fn destroy_resource_source(&self, resource: &PrimarySelectionSource) {
        self.sources.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource device.
    fn destroy_resource_device(&self, resource: &PrimarySelectionDevice) {
        self.devices.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource offer.
    fn destroy_resource_offer(&self, resource: &PrimarySelectionOffer) {
        self.offers.erase_if(|other| other.points_to(resource));
    }

    /// Sends the selection to device event.
    fn send_selection_to_device(&self, dev: Sp<PrimarySelectionDevice>, sel: Sp<dyn IDataSource>) {
        if sel.is_null() {
            dev.send_selection(Sp::null());
            return;
        }

        let offer = make_shared_cyclic(|this| {
            PrimarySelectionOffer::new(
                this,
                primary_selection::ZwpPrimarySelectionOfferV1::new(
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

        log!(
            Debug,
            "New offer {:x} for data source {:x}",
            offer.addr(),
            sel.addr()
        );

        dev.send_data_offer(offer.clone());
        offer.send_data();
        dev.send_selection(offer);
    }

    /// Sets the selection.
    pub fn set_selection(&self, source: Sp<dyn IDataSource>) {
        for o in self.offers.snapshot() {
            if let Some(src) = o.source.get().try_pin()
                && src.has_dnd()
            {
                continue;
            }
            o.dead.set(true);
        }

        let seat_manager = G_SEAT_MANAGER.pin();

        if source.is_null() {
            log!(Debug, "resetting selection");

            let pointer_focus_resource = seat_manager.state.borrow().pointer_focus_resource.clone();
            let Some(pointer_focus_resource) = pointer_focus_resource.try_pin() else {
                return;
            };

            let destdevice = self.data_device_for_client(pointer_focus_resource.client());
            if destdevice.valid() {
                self.send_selection_to_device(destdevice, Sp::null());
            }

            return;
        }

        log!(Debug, "New selection for data source {:x}", source.addr());

        let pointer_focus_resource = seat_manager.state.borrow().pointer_focus_resource.clone();
        let Some(pointer_focus_resource) = pointer_focus_resource.try_pin() else {
            return;
        };

        let destdevice = self.data_device_for_client(pointer_focus_resource.client());

        if destdevice.is_null() {
            // The pointer-focused client has no primary selection device (an
            // X11 client through Xwayland never binds one). The selection
            // stays the seat's current one: `update_selection` offers it to
            // the next pointer-focused client that has a device.
            log!(
                Debug,
                "PrimarySelectionProtocol::set_selection: the pointer-focused client has no primary selection device, keeping the selection for the next focus"
            );
            return;
        }

        self.send_selection_to_device(destdevice, source);
    }

    /// Updates the selection.
    fn update_selection(&self) {
        let seat_manager = G_SEAT_MANAGER.pin();
        let pointer_focus_resource = seat_manager.state.borrow().pointer_focus_resource.clone();
        let Some(pointer_focus_resource) = pointer_focus_resource.try_pin() else {
            return;
        };

        let selection = seat_manager
            .selection
            .borrow()
            .current_primary_selection
            .lock();
        let destdevice = self.data_device_for_client(pointer_focus_resource.client());

        if selection.is_null() || destdevice.is_null() {
            log!(
                Debug,
                "PrimarySelectionProtocol::update_selection: cannot send selection to a client without a data_device"
            );
            return;
        }

        let current = seat_manager
            .selection
            .borrow()
            .current_primary_selection
            .lock();
        self.send_selection_to_device(destdevice, current);
    }

    /// Handles pointer focus.
    fn on_pointer_focus(&self) {
        for o in self.offers.snapshot() {
            o.dead.set(true);
        }

        self.update_selection();
    }

    /// Returns the data device for client.
    fn data_device_for_client(&self, c: Option<Client>) -> Sp<PrimarySelectionDevice> {
        self.devices.find(|e| e.client() == c).unwrap_or_default()
    }
}

impl IWaylandProtocol for PrimarySelectionProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            PrimarySelectionManager::new(
                this,
                primary_selection::ZwpPrimarySelectionDeviceManagerV1::new(client, ver, id),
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
            "New primary_seletion_manager at {:x}",
            resource.addr()
        );

        // we need to do it here because protocols come before seatMgr
        if !self.listeners.borrow().on_pointer_focus_change.valid() {
            let t = self.self_.clone();
            self.listeners.borrow_mut().on_pointer_focus_change = G_SEAT_MANAGER
                .pin()
                .events
                .pointer_focus_change
                .listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.on_pointer_focus();
                    }
                });
        }
    }
}

global!(
    /// The process-wide `PrimarySelectionProtocol` instance.
    pub static PROTO_PRIMARY_SELECTION: PrimarySelectionProtocol
);
