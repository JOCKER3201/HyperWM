// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Implements:
//  - wl_data_offer
//  - wl_data_source
//  - wl_data_device
//  - wl_data_device_manager
//
// Notes:
// - The seat and input managers are reached through `try_pin()`: the compositor creates both before any client connects, but the protocol tests run the core protocols without them. Without them there is no keyboard focus (no selection is offered), no dnd pointer focus (no drag target), no touch input and no simulated pointer motion.
// - XWayland is reached through `try_pin()` (no XWayland, no X11 device or offer).
// - A null offer (a null new_id) cannot be marshalled and sends nothing.
// - `destroy_resource_manager`, `destroy_resource_device`, `destroy_resource_source` and `destroy_resource_offer` remove one kind of resource each.
// - The data source destructor reaches `PROTO_DATA` through `try_pin()`: when the protocol itself is being destroyed its slot is already empty.

use std::os::fd::{BorrowedFd, OwnedFd};

use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Fixed, Interface, Resource};

use crate::compositor::G_COMPOSITOR;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::event::event_bus::bus;
use crate::helpers::time::time::{SteadyTp, millis_steady, steady_now};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::pointer::cursor::cursor_shape_override_controller::{
    CursorShapeOverrideGroup, override_controller,
};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::data_device::{
    DataSourceBase, DataSourceType, IDataDevice, IDataOffer, IDataSource, X11DataDevice,
    X11DataOffer,
};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The wl data offer resource.
pub struct WlDataOfferResource {
    pub source: Mut<Wp<dyn IDataSource>>,
    pub self_: Mut<Wp<WlDataOfferResource>>,

    pub dead: Mut<bool>,
    pub accepted: Mut<bool>,
    pub recvd: Mut<bool>,

    pub(crate) resource: Sp<wayland::WlDataOffer>,
}

impl Object for WlDataOfferResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let source = self.source.get();
        let Some(source) = source.try_pin() else {
            return;
        };
        if !source.has_dnd() || self.dead.get() {
            return;
        }

        source.send_dnd_finished();
    }
}
hyperwm_utils::impl_castable!(WlDataOfferResource: dyn IDataOffer);

impl WlDataOfferResource {
    /// Creates the wl data offer resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlDataOfferResource>,
        resource: Sp<wayland::WlDataOffer>,
        source: Sp<dyn IDataSource>,
    ) -> WlDataOfferResource {
        let s = WlDataOfferResource {
            source: Mut::new(source.downgrade()),
            self_: Mut::new(Wp::null()),
            dead: Mut::new(false),
            accepted: Mut::new(false),
            recvd: Mut::new(false),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_destroy(move |_r| PROTO_DATA.pin().destroy_resource_offer(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_DATA.pin().destroy_resource_offer(&t.pin()));

        let t = this.clone();
        s.resource.set_accept(move |_r, _serial, mime| {
            let this = t.pin();
            let source = this.source.get();
            if !source.valid() {
                log!(Warn, "Possible bug: Accept on an offer w/o a source");
                return;
            }

            if this.dead.get() {
                log!(Warn, "Possible bug: Accept on an offer that's dead");
                return;
            }

            log!(
                Debug,
                "Offer {:x} accepts data from source {:x} with mime {}",
                this.resource.addr(),
                source.addr(),
                mime.unwrap_or("null")
            );

            source.pin().accepted(mime.unwrap_or(""));
            this.accepted.set(mime.is_some());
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
                this.resource.addr(),
                source.addr()
            );

            if !this.accepted.get() {
                log!(Warn, "Offer was never accepted, sending accept first");
                source.pin().accepted(mime);
            }

            source.pin().send(mime, send_fd);

            this.recvd.set(true);

            // Completing the drag here (when the source has dnd) is intentionally disabled.
        });

        let t = this.clone();
        s.resource.set_finish(move |_r| {
            let this = t.pin();
            this.dead.set(true);
            if !this.source.valid() || !this.recvd.get() || !this.accepted.get() {
                PROTO_DATA.pin().abort_drag();
            } else {
                PROTO_DATA.pin().complete_drag();
            }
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

        let sourceactions = source.actions();

        if self.resource.version() >= 3 && sourceactions > 0 {
            self.resource
                .send_source_actions(wayland::WlDataDeviceManagerDndAction(sourceactions));
            if sourceactions & wayland::WlDataDeviceManagerDndAction::MOVE.0 != 0 {
                self.resource
                    .send_action(wayland::WlDataDeviceManagerDndAction::MOVE);
            } else if sourceactions & wayland::WlDataDeviceManagerDndAction::COPY.0 != 0 {
                self.resource
                    .send_action(wayland::WlDataDeviceManagerDndAction::COPY);
            } else {
                log!(
                    Err,
                    "Client bug? dnd source has no action move or copy. Sending move, f this."
                );
                self.resource
                    .send_action(wayland::WlDataDeviceManagerDndAction::MOVE);
            }
        }

        for m in source.mimes() {
            log!(
                Debug,
                " | offer {:x} supports mime {}",
                self.resource.addr(),
                m
            );
            self.resource.send_offer(&m);
        }
    }
}

impl IDataOffer for WlDataOfferResource {
    fn type_(&self) -> DataSourceType {
        DataSourceType::Wayland
    }

    fn get_wayland(&self) -> Sp<WlDataOfferResource> {
        self.self_.lock()
    }

    fn get_x11(&self) -> Sp<X11DataOffer> {
        Sp::null()
    }

    fn get_source(&self) -> Sp<dyn IDataSource> {
        self.source.lock()
    }
}

/// The wl data source resource.
pub struct WlDataSourceResource {
    pub(crate) base: DataSourceBase,

    pub used: Mut<bool>,
    pub dnd: Mut<bool>,
    pub dnd_success: Mut<bool>,
    pub dropped: Mut<bool>,

    pub device: Mut<Wp<WlDataDeviceResource>>,
    pub self_: Mut<Wp<WlDataSourceResource>>,

    pub mime_types: Mut<Vec<String>>,
    pub supported_actions: Mut<u32>,

    pub(crate) resource: Sp<wayland::WlDataSource>,
}

impl Object for WlDataSourceResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.base.events.destroy.emit(());
        if let Some(proto) = PROTO_DATA.try_pin() {
            proto.on_destroy_data_source(self.self_.get());
        }
    }
}
hyperwm_utils::impl_castable!(WlDataSourceResource: dyn IDataSource);

impl WlDataSourceResource {
    /// Creates the data source resource for `device`; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<WlDataSourceResource>,
        resource: Sp<wayland::WlDataSource>,
        device: Sp<WlDataDeviceResource>,
    ) -> WlDataSourceResource {
        let s = WlDataSourceResource {
            base: DataSourceBase::default(),
            used: Mut::new(false),
            dnd: Mut::new(false),
            dnd_success: Mut::new(false),
            dropped: Mut::new(false),
            device: Mut::new(device.downgrade()),
            self_: Mut::new(Wp::null()),
            mime_types: Mut::new(Vec::new()),
            supported_actions: Mut::new(0),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            this.base.events.destroy.emit(());
            PROTO_DATA.pin().on_destroy_data_source(this.self_.get());
            PROTO_DATA.pin().destroy_resource_source(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            this.base.events.destroy.emit(());
            PROTO_DATA.pin().on_destroy_data_source(this.self_.get());
            PROTO_DATA.pin().destroy_resource_source(&this);
        });

        let t = this.clone();
        s.resource
            .set_offer(move |_r, mime| t.pin().mime_types.push(mime.to_owned()));
        let t = this.clone();
        s.resource.set_set_actions(move |_r, a| {
            let this = t.pin();
            log!(
                Debug,
                "DataSource {:x} actions {}",
                this.resource.addr(),
                a.0
            );
            this.supported_actions.set(a.0);
        });

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<WlDataSourceResource> {
        let data = wayland::WlDataSource::from_resource(res).data::<Wp<WlDataSourceResource>>();
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

impl IDataSource for WlDataSourceResource {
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
                "Compositor/App bug: WlDataSourceResource::send with non-existent mime"
            );
            return;
        }

        if !fd.is_valid() {
            // libwayland cannot dup an invalid fd and drops the event; a `BorrowedFd` of -1 is never built.
            log!(Err, "WlDataSourceResource::send: invalid fd");
            return;
        }
        // SAFETY: `fd` is a valid descriptor owned by this function until it returns.
        let borrowed = unsafe { BorrowedFd::borrow_raw(fd.get()) };
        self.resource.send_send(mime, borrowed);
    }

    fn accepted(&self, mime: &str) {
        if mime.is_empty() {
            self.resource.send_target(None);
            return;
        }

        if !self.mime_types.any(|m| m == mime) {
            log!(
                Err,
                "Compositor/App bug: WlDataSourceResource::accepted with non-existent mime"
            );
            return;
        }

        self.resource.send_target(Some(mime));
    }

    fn cancelled(&self) {
        self.resource.send_cancelled();
    }

    fn has_dnd(&self) -> bool {
        self.dnd.get()
    }

    fn dnd_done(&self) -> bool {
        self.dnd_success.get()
    }

    fn error(&self, code: u32, msg: &str) {
        self.resource.error(code, msg);
    }

    fn send_dnd_finished(&self) {
        if self.resource.version() < 3 {
            return;
        }
        self.resource.send_dnd_finished();
    }

    fn actions(&self) -> u32 {
        self.supported_actions.get()
    }

    fn type_(&self) -> DataSourceType {
        DataSourceType::Wayland
    }

    fn send_dnd_drop_performed(&self) {
        if self.resource.version() < 3 {
            return;
        }
        self.resource.send_dnd_drop_performed();
        self.dropped.set(true);
    }

    fn send_dnd_action(&self, a: wayland::WlDataDeviceManagerDndAction) {
        if self.resource.version() < 3 {
            return;
        }
        self.resource.send_action(a);
    }
}

/// The wl data device resource.
pub struct WlDataDeviceResource {
    pub self_: Mut<Wp<WlDataDeviceResource>>,

    pub(crate) resource: Sp<wayland::WlDataDevice>,
    pub(crate) client: Mut<Option<Client>>,

    pub(crate) entered: Mut<Wp<WlSurfaceResource>>,
}

impl Object for WlDataDeviceResource {}
hyperwm_utils::impl_castable!(WlDataDeviceResource: dyn IDataDevice);

impl WlDataDeviceResource {
    /// Creates the wl data device resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlDataDeviceResource>,
        resource: Sp<wayland::WlDataDevice>,
    ) -> WlDataDeviceResource {
        let s = WlDataDeviceResource {
            self_: Mut::new(Wp::null()),
            resource,
            client: Mut::new(None),
            entered: Mut::new(Wp::null()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_release(move |_r| PROTO_DATA.pin().destroy_resource_device(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_DATA.pin().destroy_resource_device(&t.pin()));

        s.client.set(Some(s.resource.client()));

        s.resource.set_set_selection(|_r, source_r, _serial| {
            let source = match source_r {
                Some(source_r) => WlDataSourceResource::from_resource(source_r),
                None => Sp::null(),
            };
            if source.is_null() {
                log!(Debug, "Reset selection received");
                if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
                    seat_manager.set_current_selection(Sp::null());
                }
                return;
            }

            if source.used.get() {
                log!(
                    Warn,
                    "setSelection on a used resource. By protocol, this is a violation, but firefox et al insist on doing this."
                );
            }

            source.mark_used();

            if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
                seat_manager.set_current_selection(upcast!(source, dyn IDataSource));
            }
        });

        s.resource.set_start_drag(|_r, source_r, origin, icon, _serial| {
            let source = match source_r {
                Some(source_r) => WlDataSourceResource::from_resource(source_r),
                None => Sp::null(),
            };
            if source.is_null() {
                log!(Err, "No source in drag");
                return;
            }

            if source.used.get() {
                log!(
                    Warn,
                    "setSelection on a used resource. By protocol, this is a violation, but firefox et al insist on doing this."
                );
            }

            source.mark_used();

            source.dnd.set(true);

            let icon = match icon {
                Some(icon) => WlSurfaceResource::from_resource(icon),
                None => Sp::null(),
            };
            PROTO_DATA
                .pin()
                .initiate_drag(source.downgrade(), icon, WlSurfaceResource::from_resource(origin));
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
}

impl IDataDevice for WlDataDeviceResource {
    fn get_wayland(&self) -> Sp<WlDataDeviceResource> {
        self.self_.lock()
    }

    fn get_x11(&self) -> Sp<X11DataDevice> {
        Sp::null()
    }

    fn send_data_offer(&self, offer: Sp<dyn IDataOffer>) {
        if offer.is_null() {
            // A null offer sends nothing (see the file header).
            return;
        }
        let wl = offer.get_wayland();
        if wl.valid() {
            self.resource.send_data_offer(&wl.resource);
        }
        //FIXME: X11
    }

    fn send_enter(
        &self,
        serial: u32,
        surf: Sp<WlSurfaceResource>,
        local: &Vector2D,
        offer: Sp<dyn IDataOffer>,
    ) {
        let wl = offer.get_wayland();
        if wl.valid() {
            self.resource.send_enter(
                serial,
                &surf.get_resource(),
                Fixed::from_f64(local.x),
                Fixed::from_f64(local.y),
                Some(&wl.resource),
            );
        }

        self.entered.set(surf.downgrade());

        // FIXME: X11
    }

    fn send_leave(&self) {
        if !self.entered.valid() {
            return;
        }

        self.entered.reset();
        self.resource.send_leave();
    }

    fn send_motion(&self, time_ms: u32, local: &Vector2D) {
        self.resource
            .send_motion(time_ms, Fixed::from_f64(local.x), Fixed::from_f64(local.y));
    }

    fn send_drop(&self) {
        self.resource.send_drop();
    }

    fn send_selection(&self, offer: Sp<dyn IDataOffer>) {
        if offer.is_null() {
            self.resource.send_selection_raw(None);
        } else {
            let wl = offer.get_wayland();
            if wl.valid() {
                self.resource.send_selection(Some(&wl.resource));
            }
        }
    }

    fn type_(&self) -> DataSourceType {
        DataSourceType::Wayland
    }
}

/// The wl data device manager resource.
pub struct WlDataDeviceManagerResource {
    pub device: Mut<Wp<WlDataDeviceResource>>,
    pub sources: Mut<Vec<Wp<WlDataSourceResource>>>,

    pub(crate) resource: Sp<wayland::WlDataDeviceManager>,
}

impl Object for WlDataDeviceManagerResource {}
hyperwm_utils::impl_castable!(WlDataDeviceManagerResource);

impl WlDataDeviceManagerResource {
    /// Creates the wl data device manager resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlDataDeviceManagerResource>,
        resource: Sp<wayland::WlDataDeviceManager>,
    ) -> WlDataDeviceManagerResource {
        let s = WlDataDeviceManagerResource {
            device: Mut::new(Wp::null()),
            sources: Mut::new(Vec::new()),
            resource,
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_DATA.pin().destroy_resource_manager(&t.pin()));

        let t = this.clone();
        s.resource.set_create_data_source(move |r, id| {
            let this = t.pin();
            this.sources.erase_if(|e| e.expired());

            let device = this.device.lock();
            let resource = make_shared_cyclic(|source| {
                WlDataSourceResource::new(
                    source,
                    wayland::WlDataSource::new(&r.client(), r.version(), id),
                    device,
                )
            });
            PROTO_DATA.pin().sources.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_DATA.pin().sources.pop();
                drop(last);
                return;
            }

            if !this.device.valid() {
                log!(Warn, "New data source before a device was created");
            }

            resource.self_.set(resource.downgrade());

            this.sources.push(resource.downgrade());

            log!(Debug, "New data source bound at {:x}", resource.addr());
        });

        let t = this.clone();
        s.resource.set_get_data_device(move |r, id, _seat| {
            let this = t.pin();
            let resource = make_shared_cyclic(|device| {
                WlDataDeviceResource::new(
                    device,
                    wayland::WlDataDevice::new(&r.client(), r.version(), id),
                )
            });
            PROTO_DATA.pin().devices.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_DATA.pin().devices.pop();
                drop(last);
                return;
            }

            resource.self_.set(resource.downgrade());

            for s in this.sources.snapshot() {
                let Some(s) = s.try_pin() else {
                    continue;
                };
                s.device.set(resource.downgrade());
            }

            log!(Debug, "New data device bound at {:x}", resource.addr());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The drag-and-drop state.
#[derive(Default)]
pub(crate) struct DndState {
    pub(crate) focused_device: Wp<dyn IDataDevice>,
    pub(crate) current_source: Wp<dyn IDataSource>,
    pub(crate) dnd_surface: Wp<WlSurfaceResource>,
    pub(crate) origin_surface: Wp<WlSurfaceResource>,
    pub(crate) touch_pos: Option<Vector2D>,
    pub(crate) overridden_cursor: bool,
    pub(crate) dnd_surface_destroy: ListenerHandle,
    pub(crate) dnd_surface_commit: ListenerHandle,

    // for ending a dnd
    pub(crate) mouse_move: ListenerHandle,
    pub(crate) mouse_button: ListenerHandle,
    pub(crate) touch_up: ListenerHandle,
    pub(crate) touch_move: ListenerHandle,
    pub(crate) tablet_tip: ListenerHandle,
}

/// The signal listeners of the wl data device protocol.
#[derive(Default)]
pub(crate) struct WlDataDeviceProtocolListeners {
    pub(crate) on_keyboard_focus_change: ListenerHandle,
    pub(crate) on_dnd_pointer_focus_change: ListenerHandle,
}

/// The wl data device protocol: its global and bound objects.
pub struct WlDataDeviceProtocol {
    pub(crate) base: WaylandProtocolBase,

    pub(crate) managers: Mut<Vec<Sp<WlDataDeviceManagerResource>>>,
    pub(crate) devices: Mut<Vec<Sp<WlDataDeviceResource>>>,
    pub(crate) sources: Mut<Vec<Sp<WlDataSourceResource>>>,
    pub(crate) offers: Mut<Vec<Sp<WlDataOfferResource>>>,

    pub(crate) dnd: Mut<DndState>,

    pub(crate) listeners: Mut<WlDataDeviceProtocolListeners>,

    pub(crate) self_: Mut<Wp<WlDataDeviceProtocol>>,
}

impl Object for WlDataDeviceProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WlDataDeviceProtocol: dyn IWaylandProtocol);

/// Takes the pending dnd listeners and the focus listeners out of their slot (each is reset), so they drop outside the borrow of the state.
fn take_listener(slot: &mut ListenerHandle) -> ListenerHandle {
    std::mem::take(slot)
}

impl WlDataDeviceProtocol {
    /// Creates the wl data device protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlDataDeviceProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WlDataDeviceProtocol {
        let s = WlDataDeviceProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            devices: Mut::new(Vec::new()),
            sources: Mut::new(Vec::new()),
            offers: Mut::new(Vec::new()),
            dnd: Mut::new(DndState::default()),
            listeners: Mut::new(WlDataDeviceProtocolListeners::default()),
            self_: Mut::new(this.clone()),
        };

        let t = this.clone();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let Some(this) = t.try_pin() else {
                return;
            };
            // Without a seat manager there are no focus changes to follow (`try_pin`, see the file header).
            let Some(seat_manager) = G_SEAT_MANAGER.try_pin() else {
                return;
            };
            let t1 = t.clone();
            let keyboard = seat_manager.events.keyboard_focus_change.listen(move |_| {
                if let Some(this) = t1.try_pin() {
                    this.on_keyboard_focus();
                }
            });
            let t2 = t.clone();
            let dnd = seat_manager
                .events
                .dnd_pointer_focus_change
                .listen(move |_| {
                    if let Some(this) = t2.try_pin() {
                        this.on_dnd_pointer_focus();
                    }
                });
            let mut listeners = this.listeners.borrow_mut();
            listeners.on_keyboard_focus_change = keyboard;
            listeners.on_dnd_pointer_focus_change = dnd;
        });

        s
    }

    /// Destroys the resource manager.
    pub(crate) fn destroy_resource_manager(&self, seat: &WlDataDeviceManagerResource) {
        self.managers.erase_if(|other| other.points_to(seat));
    }

    /// Destroys the resource device.
    pub(crate) fn destroy_resource_device(&self, resource: &WlDataDeviceResource) {
        self.devices.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource source.
    pub(crate) fn destroy_resource_source(&self, resource: &WlDataSourceResource) {
        self.sources.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource offer.
    pub(crate) fn destroy_resource_offer(&self, resource: &WlDataOfferResource) {
        self.offers.erase_if(|other| other.points_to(resource));
    }

    /// Returns the data device for client.
    pub(crate) fn data_device_for_client(&self, c: &Client) -> Sp<dyn IDataDevice> {
        if let Some(xwayland) = crate::xwayland::xwayland::G_XWAYLAND.try_pin()
            && let Some(server) = xwayland.server.get().try_deref()
            && server.xwayland_client.get().as_ref() == Some(c)
        {
            return upcast!(xwayland.wm.pin().get_data_device(), dyn IDataDevice);
        }

        match self.devices.find(|e| e.client().as_ref() == Some(c)) {
            Some(device) => upcast!(device, dyn IDataDevice),
            None => Sp::null(),
        }
    }

    /// Sends the selection to device event.
    pub(crate) fn send_selection_to_device(
        &self,
        dev: Sp<dyn IDataDevice>,
        sel: Sp<dyn IDataSource>,
    ) {
        if sel.is_null() {
            dev.send_selection(Sp::null());
            return;
        }

        let mut offer: Sp<dyn IDataOffer> = Sp::null();

        let wl = dev.get_wayland();
        if wl.valid() {
            let new_offer = make_shared_cyclic(|o| {
                WlDataOfferResource::new(
                    o,
                    wayland::WlDataOffer::new(&wl.resource.client(), wl.resource.version(), 0),
                    sel.clone(),
                )
            });
            self.offers.push(new_offer.clone());
            if !new_offer.good() {
                wl.resource.no_memory();
                let last = self.offers.pop();
                drop(last);
                return;
            }
            new_offer.source.set(sel.downgrade());
            new_offer.self_.set(new_offer.downgrade());
            offer = upcast!(new_offer, dyn IDataOffer);
        } else if dev.get_x11().valid() {
            let keyboard_focus = G_SEAT_MANAGER
                .try_pin()
                .map(|s| s.state.borrow().keyboard_focus.lock())
                .unwrap_or_default();
            offer = crate::xwayland::xwayland::G_XWAYLAND
                .pin()
                .wm
                .pin()
                .create_x11_data_offer(keyboard_focus, sel.clone());
        }

        if offer.is_null() {
            log!(Err, "No offer could be created in sendSelectionToDevice");
            return;
        }

        log!(
            Debug,
            "New {} offer {:x} for data source {:x}",
            if offer.type_() == DataSourceType::Wayland {
                "wayland"
            } else {
                "X11"
            },
            offer.addr(),
            sel.addr()
        );

        dev.send_data_offer(offer.clone());
        let wl = offer.get_wayland();
        if wl.valid() {
            wl.send_data();
        }
        dev.send_selection(offer);
    }

    /// Handles destroy data source.
    pub(crate) fn on_destroy_data_source(&self, source: Wp<WlDataSourceResource>) {
        if self.dnd.borrow().current_source == source {
            self.abort_drag();
        }
    }

    /// Sets the selection.
    pub(crate) fn set_selection(&self, source: Sp<dyn IDataSource>) {
        for o in self.offers.snapshot() {
            if let Some(src) = o.source.get().try_pin() {
                if src.has_dnd() {
                    continue;
                }
            }
            o.dead.set(true);
        }

        // Without a seat manager there is no keyboard focus (`try_pin`, see the file header).
        let focus_resource = G_SEAT_MANAGER
            .try_pin()
            .map(|s| s.state.borrow().keyboard_focus_resource.lock())
            .unwrap_or_default();

        if source.is_null() {
            log!(Debug, "resetting selection");

            if focus_resource.is_null() {
                return;
            }

            let Some(client) = focus_resource.client() else {
                return;
            };
            let destdevice = self.data_device_for_client(&client);
            if destdevice.valid() && destdevice.type_() == DataSourceType::Wayland {
                self.send_selection_to_device(destdevice, Sp::null());
            }

            return;
        }

        log!(Debug, "New selection for data source {:x}", source.addr());

        if focus_resource.is_null() {
            return;
        }

        let Some(client) = focus_resource.client() else {
            return;
        };
        let destdevice = self.data_device_for_client(&client);

        if destdevice.is_null() {
            log!(
                Debug,
                "WlDataDeviceProtocol::set_selection: cannot send selection to a client without a data_device"
            );
            return;
        }

        if destdevice.type_() != DataSourceType::Wayland {
            log!(
                Debug,
                "WlDataDeviceProtocol::set_selection: ignoring X11 data device"
            );
            return;
        }

        self.send_selection_to_device(destdevice, source);
    }

    /// Updates the selection.
    pub(crate) fn update_selection(&self) {
        // Without a seat manager there is no keyboard focus (`try_pin`, see the file header).
        let Some(seat_manager) = G_SEAT_MANAGER.try_pin() else {
            return;
        };
        let focus_resource = seat_manager.state.borrow().keyboard_focus_resource.lock();
        if focus_resource.is_null() {
            return;
        }

        let Some(client) = focus_resource.client() else {
            return;
        };
        let destdevice = self.data_device_for_client(&client);

        if destdevice.is_null() {
            log!(
                Debug,
                "WlDataDeviceProtocol::on_keyboard_focus: cannot send selection to a client without a data_device"
            );
            return;
        }

        let selection = seat_manager.selection.borrow().current_selection.lock();
        self.send_selection_to_device(destdevice, selection);
    }

    /// Handles keyboard focus.
    pub(crate) fn on_keyboard_focus(&self) {
        for o in self.offers.snapshot() {
            if let Some(src) = o.source.get().try_pin() {
                if src.has_dnd() {
                    continue;
                }
            }
            o.dead.set(true);
        }

        self.update_selection();
    }

    /// Handles drag-and-drop pointer focus.
    pub(crate) fn on_dnd_pointer_focus(&self) {
        for o in self.offers.snapshot() {
            if let Some(src) = o.source.get().try_pin() {
                if !src.has_dnd() {
                    continue;
                }
            }
            o.dead.set(true);
        }

        self.update_drag();
    }

    /// Handles initiate drag.
    pub(crate) fn initiate_drag(
        &self,
        current_source: Wp<WlDataSourceResource>,
        drag_surface: Sp<WlSurfaceResource>,
        origin: Sp<WlSurfaceResource>,
    ) {
        if self.dnd.borrow().current_source.valid() {
            log!(Warn, "New drag started while old drag still active??");
            self.abort_drag();
        }

        override_controller().set_override("grabbing", CursorShapeOverrideGroup::Dnd);
        self.dnd.borrow_mut().overridden_cursor = true;

        // For touch-initiated drags, anchor the drag icon to the touch point
        // right away. Until the first touch motion arrives it would otherwise
        // be rendered at the (possibly far away) mouse cursor position.
        if let Some(input_manager) = G_INPUT_MANAGER.try_pin() {
            if input_manager.last_input_touch.get() {
                let pos = input_manager.touch_data.borrow().last_touch_pos;
                self.dnd.borrow_mut().touch_pos = Some(pos);
            }
        }

        log!(
            Debug,
            "initiate_drag: source {:x}, surface: {:x}, origin: {:x}",
            current_source.addr(),
            drag_surface.addr(),
            origin.addr()
        );

        current_source.pin().used.set(true);

        {
            let mut dnd = self.dnd.borrow_mut();
            dnd.current_source = upcast!(current_source, dyn IDataSource);
            dnd.origin_surface = origin.downgrade();
            dnd.dnd_surface = drag_surface.downgrade();
        }
        let this = self.self_.get();
        if drag_surface.valid() {
            drag_surface.pending.borrow_mut().updated.dnd_icon = true;
            let t = this.clone();
            let destroy = drag_surface.events.destroy.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.abort_drag();
                }
            });
            let t = this.clone();
            let commit = drag_surface.events.commit.listen(move |_| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                let dnd_surface = this.dnd.borrow().dnd_surface.clone();
                let dnd_surface = dnd_surface.pin();
                if dnd_surface.current.borrow().texture.valid() && !dnd_surface.mapped.get() {
                    dnd_surface.map();
                    return;
                }

                if !dnd_surface.current.borrow().texture.valid() && dnd_surface.mapped.get() {
                    dnd_surface.unmap();
                }
            });
            let old = {
                let mut dnd = self.dnd.borrow_mut();
                (
                    std::mem::replace(&mut dnd.dnd_surface_destroy, destroy),
                    std::mem::replace(&mut dnd.dnd_surface_commit, commit),
                )
            };
            drop(old);
        }

        let event_bus = bus();

        let t = this.clone();
        let mouse_button = event_bus
            .events
            .input
            .mouse
            .button
            .listen(move |(e, _info)| {
                if e.state == wayland::WlPointerButtonState::RELEASED {
                    log!(Debug, "Dropping drag on mouseUp");
                    if let Some(this) = t.try_pin() {
                        this.drop_drag();
                    }
                }
            });

        let t = this.clone();
        let touch_up = event_bus.events.input.touch.up.listen(move |_| {
            log!(Debug, "Dropping drag on touchUp");
            if let Some(this) = t.try_pin() {
                this.drop_drag();
            }
        });

        let t = this.clone();
        let tablet_tip = event_bus.events.input.tablet.tip.listen(move |(e, _info)| {
            if !e.in_ {
                log!(Debug, "Dropping drag on tablet tipUp");
                if let Some(this) = t.try_pin() {
                    this.drop_drag();
                }
            }
        });

        let t = this.clone();
        let mouse_move = event_bus
            .events
            .input
            .mouse
            .move_
            .listen(move |(pos, _info)| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                let focused_device = this.dnd.borrow().focused_device.clone();
                let dnd_pointer_focus = G_SEAT_MANAGER
                    .try_pin()
                    .map(|s| s.state.borrow().dnd_pointer_focus.clone())
                    .unwrap_or_default();
                if focused_device.valid() && dnd_pointer_focus.valid() {
                    let surf = DesktopWlSurface::from_resource(dnd_pointer_focus.lock());

                    if surf.is_null() {
                        return;
                    }

                    let b = surf.get_surface_box_global();

                    let Some(b) = b else {
                        return;
                    };

                    focused_device
                        .pin()
                        .send_motion(millis_steady(&steady_now()) as u32, &(*pos - b.pos()));
                    log!(Debug, "Drag motion {}", *pos - b.pos());
                }
            });

        let t = this.clone();
        let touch_move = event_bus
            .events
            .input
            .touch
            .motion
            .listen(move |(e, _info)| {
                // Mirror the mouse drag path: the input layer refocuses the dnd pointer
                // focus from the global touch position; here we just send surface-local
                // motion against the currently focused dnd surface.
                let Some(this) = t.try_pin() else {
                    return;
                };
                let focused_device = this.dnd.borrow().focused_device.clone();
                let dnd_pointer_focus = G_SEAT_MANAGER
                    .try_pin()
                    .map(|s| s.state.borrow().dnd_pointer_focus.clone())
                    .unwrap_or_default();
                if focused_device.valid() && dnd_pointer_focus.valid() {
                    let surf = DesktopWlSurface::from_resource(dnd_pointer_focus.lock());

                    if surf.is_null() {
                        return;
                    }

                    let b = surf.get_surface_box_global();

                    let Some(b) = b else {
                        return;
                    };

                    // The last touch position of the input manager (`try_pin`, see the file header).
                    let pos = G_INPUT_MANAGER
                        .try_pin()
                        .map(|i| i.touch_data.borrow().last_touch_pos)
                        .unwrap_or_default();

                    this.dnd.borrow_mut().touch_pos = Some(pos);

                    focused_device
                        .pin()
                        .send_motion(e.time_ms, &(pos - b.pos()));
                    log!(Debug, "Drag motion {}", pos - b.pos());
                }
            });

        let old = {
            let mut dnd = self.dnd.borrow_mut();
            (
                std::mem::replace(&mut dnd.mouse_button, mouse_button),
                std::mem::replace(&mut dnd.touch_up, touch_up),
                std::mem::replace(&mut dnd.tablet_tip, tablet_tip),
                std::mem::replace(&mut dnd.mouse_move, mouse_move),
                std::mem::replace(&mut dnd.touch_move, touch_move),
            )
        };
        drop(old);
        drop(event_bus);

        // unfocus the pointer from the surface, this is part of """standard""" wayland procedure and gtk will freak out if this isn't happening.
        // BTW, the spec does NOT require this explicitly...
        // Fuck you gtk.
        if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
            let lastdndfocus = seat_manager.state.borrow().dnd_pointer_focus.clone();
            seat_manager.set_pointer_focus(Sp::null(), &Vector2D::default());
            seat_manager.state.borrow_mut().dnd_pointer_focus = lastdndfocus;
        }

        // make a new offer, etc
        self.update_drag();
    }

    /// Updates the drag.
    pub(crate) fn update_drag(&self) {
        if !self.dnd_active() {
            return;
        }

        let focused_device = self.dnd.borrow().focused_device.clone();
        if let Some(focused_device) = focused_device.try_pin() {
            focused_device.send_leave();
        }

        // Without a seat manager there is no dnd pointer focus (`try_pin`, see the file header).
        let surface = G_SEAT_MANAGER
            .try_pin()
            .map(|s| s.state.borrow().dnd_pointer_focus.lock())
            .unwrap_or_default();
        if surface.is_null() {
            return;
        }

        let device = match surface.client() {
            Some(client) => self.data_device_for_client(&client),
            None => Sp::null(),
        };
        self.dnd.borrow_mut().focused_device = device.downgrade();

        if device.is_null() {
            return;
        }

        let mut offer: Sp<dyn IDataOffer> = Sp::null();

        let current_source = self.dnd.borrow().current_source.clone();
        let wl = device.get_wayland();
        if wl.valid() {
            let new_offer = make_shared_cyclic(|o| {
                WlDataOfferResource::new(
                    o,
                    wayland::WlDataOffer::new(&wl.resource.client(), wl.resource.version(), 0),
                    current_source.lock(),
                )
            });
            self.offers.push(new_offer.clone());
            if !new_offer.good() {
                wl.resource.no_memory();
                let last = self.offers.pop();
                drop(last);
                return;
            }
            new_offer.source.set(current_source.clone());
            new_offer.self_.set(new_offer.downgrade());
            offer = upcast!(new_offer, dyn IDataOffer);
        } else if device.get_x11().valid() {
            let keyboard_focus = G_SEAT_MANAGER
                .try_pin()
                .map(|s| s.state.borrow().keyboard_focus.lock())
                .unwrap_or_default();
            offer = crate::xwayland::xwayland::G_XWAYLAND
                .pin()
                .wm
                .pin()
                .create_x11_data_offer(keyboard_focus, current_source.lock());
        }

        if offer.is_null() {
            log!(Err, "No offer could be created in updateDrag");
            return;
        }

        log!(
            Debug,
            "New {} dnd offer {:x} for data source {:x}",
            if offer.type_() == DataSourceType::Wayland {
                "wayland"
            } else {
                "X11"
            },
            offer.addr(),
            current_source.addr()
        );

        device.send_data_offer(offer.clone());
        let wl = offer.get_wayland();
        if wl.valid() {
            wl.send_data();
        }
        let local = surface.current.borrow().size / 2.0;
        device.send_enter(
            G_COMPOSITOR.pin().display().next_serial(),
            surface,
            &local,
            offer,
        );
    }

    /// Handles cleanup drag-and-drop state.
    pub(crate) fn cleanup_dnd_state(
        &self,
        reset_device: bool,
        reset_source: bool,
        simulate_input: bool,
    ) {
        let old = {
            let mut dnd = self.dnd.borrow_mut();
            dnd.dnd_surface = Wp::null();
            let old = (
                take_listener(&mut dnd.dnd_surface_commit),
                take_listener(&mut dnd.dnd_surface_destroy),
                take_listener(&mut dnd.mouse_button),
                take_listener(&mut dnd.mouse_move),
                take_listener(&mut dnd.touch_up),
                take_listener(&mut dnd.touch_move),
                take_listener(&mut dnd.tablet_tip),
            );
            dnd.touch_pos = None;
            old
        };
        drop(old);

        if reset_device {
            self.dnd.borrow_mut().focused_device = Wp::null();
        }
        if reset_source {
            self.dnd.borrow_mut().current_source = Wp::null();
        }

        if simulate_input {
            // The input and seat managers are reached through `try_pin` (see the file header).
            if let Some(input_manager) = G_INPUT_MANAGER.try_pin() {
                input_manager.simulate_mouse_movement();
            }
            if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
                seat_manager.resend_enter_events();
            }
        }
    }

    /// Drops the drag.
    pub(crate) fn drop_drag(&self) {
        let (focused_device, current_source) = {
            let dnd = self.dnd.borrow();
            (dnd.focused_device.clone(), dnd.current_source.clone())
        };
        if !focused_device.valid() || !current_source.valid() {
            if current_source.valid() {
                self.abort_drag();
            }
            return;
        }

        if !self.was_drag_successful() {
            self.abort_drag();
            return;
        }

        focused_device.pin().send_drop();

        if focused_device.pin().get_x11().valid() {
            focused_device.pin().send_leave();
            if self.dnd.borrow().overridden_cursor {
                override_controller().unset_override(CursorShapeOverrideGroup::Dnd);
            }
            self.dnd.borrow_mut().overridden_cursor = false;
            self.cleanup_dnd_state(true, true, true);
            return;
        }

        focused_device.pin().send_leave();
        if self.dnd.borrow().overridden_cursor {
            override_controller().unset_override(CursorShapeOverrideGroup::Dnd);
        }
        self.dnd.borrow_mut().overridden_cursor = false;
        self.cleanup_dnd_state(false, false, false);
    }

    /// Returns whether it drag successful.
    pub(crate) fn was_drag_successful(&self) -> bool {
        let current_source = self.dnd.borrow().current_source.clone();
        if !current_source.valid() {
            return false;
        }

        for o in self.offers.snapshot() {
            if o.dead.get() || o.source.get() != current_source {
                continue;
            }

            if o.recvd.get() || o.accepted.get() {
                return true;
            }
        }

        let focused_device = self.dnd.borrow().focused_device.clone();
        if focused_device.pin().get_x11().valid() {
            return true;
        }

        false
    }

    /// Handles complete drag.
    pub(crate) fn complete_drag(&self) {
        let (focused_device, current_source) = {
            let dnd = self.dnd.borrow();
            (dnd.focused_device.clone(), dnd.current_source.clone())
        };
        if !focused_device.valid() && !current_source.valid() {
            return;
        }

        if let Some(current_source) = current_source.try_pin() {
            current_source.send_dnd_drop_performed();
            current_source.send_dnd_finished();
        }

        self.cleanup_dnd_state(true, true, true);
    }

    /// Handles abort drag.
    pub(crate) fn abort_drag(&self) {
        self.cleanup_dnd_state(false, false, false);

        if self.dnd.borrow().overridden_cursor {
            override_controller().unset_override(CursorShapeOverrideGroup::Dnd);
        }
        self.dnd.borrow_mut().overridden_cursor = false;

        let (focused_device, current_source) = {
            let dnd = self.dnd.borrow();
            (dnd.focused_device.clone(), dnd.current_source.clone())
        };
        if !focused_device.valid() && !current_source.valid() {
            return;
        }

        if let Some(focused_device) = focused_device.try_pin() {
            let x11_device = focused_device.get_x11();
            if x11_device.valid() {
                x11_device.force_cleanup_dnd();
            }
            focused_device.send_leave();
        }

        if let Some(current_source) = current_source.try_pin() {
            current_source.cancelled();
        }

        {
            let mut dnd = self.dnd.borrow_mut();
            dnd.focused_device = Wp::null();
            dnd.current_source = Wp::null();
        }

        // The input and seat managers are reached through `try_pin` (see the file header).
        if let Some(input_manager) = G_INPUT_MANAGER.try_pin() {
            input_manager.simulate_mouse_movement();
        }
        if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
            seat_manager.resend_enter_events();
        }
    }

    /// Renders and damages the dnd icon, if present.
    pub fn render_dnd(
        &self,
        ctx: &crate::render::context::RenderContext,
        monitor: MonitorSp,
        when: &SteadyTp,
    ) {
        let dnd_surface = self.dnd.borrow().dnd_surface.clone();
        let Some(dnd_surface) = dnd_surface.try_pin() else {
            return;
        };
        if !dnd_surface.current.borrow().texture.valid() {
            return;
        }

        // The internal mouse coordinates of the input manager (`try_pin`, see the file header).
        let touch_pos = self.dnd.borrow().touch_pos;
        let pos = touch_pos.unwrap_or_else(|| {
            G_INPUT_MANAGER
                .try_pin()
                .map(|i| i.get_mouse_coords_internal())
                .unwrap_or_default()
        });

        let mut surface_pos = pos;

        surface_pos += dnd_surface.current.borrow().offset;

        let size = dnd_surface.current.borrow().size;
        let mut b = CBox::from_pos_size(surface_pos, size);
        b.translate(&(-monitor.position.get()))
            .scale(monitor.scale.get() as f64)
            .round();

        crate::render::renderer::Renderer::add_pass_element(
            ctx,
            hyperwm_utils::upcast!(
                hyperwm_utils::memory::make_unique(
                    crate::render::pass::tex_pass_element::TexPassElement::new(
                        crate::render::pass::tex_pass_element::TexRenderData {
                            tex: dnd_surface.current.borrow().texture.clone(),
                            box_: b,
                            ..Default::default()
                        },
                    )
                ),
                dyn crate::render::pass::pass_element::IPassElement
            ),
        );

        let mut damage_box = CBox::from_pos_size(surface_pos, size);
        damage_box.expand(5.0);
        if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
            renderer.damage_box(&damage_box);
        }

        dnd_surface.frame(when);
    }

    /// The number of manager, device, source and offer resources (for tests).
    pub fn resource_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.managers.len(),
            self.devices.len(),
            self.sources.len(),
            self.offers.len(),
        )
    }

    /// Whether a drag is active; the input layer uses it to force a refocus.
    // TODO: move handling to the seat manager
    pub fn dnd_active(&self) -> bool {
        self.dnd.borrow().current_source.valid()
    }

    /// Aborts the drag if one is present; called when escape is pressed, for the moments where a drag gets stuck.
    pub fn abort_dnd_if_present(&self) {
        if !self.dnd_active() {
            return;
        }
        self.abort_drag();
    }
}

impl IWaylandProtocol for WlDataDeviceProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            WlDataDeviceManagerResource::new(
                this,
                wayland::WlDataDeviceManager::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let last = self.managers.pop();
            drop(last);
            return;
        }

        log!(Debug, "New datamgr resource bound at {:x}", resource.addr());
    }
}

global!(
    /// The process-wide `WlDataDeviceProtocol` instance.
    pub static PROTO_DATA: WlDataDeviceProtocol
);
