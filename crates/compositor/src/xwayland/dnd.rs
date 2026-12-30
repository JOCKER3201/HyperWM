// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The X11 data offer and data device live here and are re-exported by `protocols::types::data_device` (docs/PICTURE.md section 4.18).
// XdndPosition packs the root coordinates as two 16-bit fields.

use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_x11::x11rb::protocol::xproto;

use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::xwayland_manager::G_XWAYLAND_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::{WlDataDeviceResource, WlDataOfferResource};
use crate::protocols::types::data_device::{
    DataSourceBase, DataSourceType, IDataDevice, IDataOffer, IDataSource,
};
use crate::xwayland::x_surface::XWaylandSurface;
use crate::xwayland::xwayland::{G_XWAYLAND, x_atom};

pub const XDND_VERSION: u32 = 5;

const PROPERTY_FORMAT_32BIT: u8 = 32;
const PROPERTY_LENGTH: u32 = 1;
const PROPERTY_OFFSET: u32 = 0;

fn dnd_action_to_atom(actions: u32) -> u32 {
    if actions & wayland::WlDataDeviceManagerDndAction::COPY.0 != 0 {
        x_atom("XdndActionCopy")
    } else if actions & wayland::WlDataDeviceManagerDndAction::MOVE.0 != 0 {
        x_atom("XdndActionMove")
    } else if actions & wayland::WlDataDeviceManagerDndAction::ASK.0 != 0 {
        x_atom("XdndActionAsk")
    } else {
        0 // XCB_ATOM_NONE
    }
}

/// A data offer made to X11 clients.
#[derive(Default)]
pub struct X11DataOffer {
    pub source: Mut<Wp<dyn IDataSource>>,
    pub self_: Mut<Wp<X11DataOffer>>,
    pub xwayland_surface: Mut<Wp<XWaylandSurface>>,
}

impl Object for X11DataOffer {}
hyperwm_utils::impl_castable!(X11DataOffer: dyn IDataOffer);

impl IDataOffer for X11DataOffer {
    /// `type()`.
    fn type_(&self) -> DataSourceType {
        DataSourceType::X11
    }

    /// Returns the wayland.
    fn get_wayland(&self) -> Sp<WlDataOfferResource> {
        Sp::null()
    }

    /// Returns the x11.
    fn get_x11(&self) -> Sp<X11DataOffer> {
        self.self_.lock()
    }

    /// Returns the source.
    fn get_source(&self) -> Sp<dyn IDataSource> {
        self.source.lock()
    }

    /// Marks the dead.
    fn mark_dead(&self) {
        if let Some(xwayland) = G_XWAYLAND.try_pin()
            && let Some(wm) = xwayland.wm.try_pin()
        {
            let me = self.self_.get();
            wm.dnd_data_offers.erase_if(|o| *o == me);
        }
    }
}

/// A data source backed by an X11 drag.
pub struct X11DataSource {
    base: DataSourceBase,
    pub dnd: Mut<bool>,
    pub dnd_success: Mut<bool>,
    pub dropped: Mut<bool>,
    pub mime_types: Mut<Vec<String>>,
    pub supported_actions: Mut<u32>,
}

impl Default for X11DataSource {
    fn default() -> Self {
        X11DataSource {
            base: DataSourceBase::default(),
            dnd: Mut::new(true),
            dnd_success: Mut::new(false),
            dropped: Mut::new(false),
            mime_types: Mut::new(Vec::new()),
            supported_actions: Mut::new(0),
        }
    }
}

impl Object for X11DataSource {}
hyperwm_utils::impl_castable!(X11DataSource: dyn IDataSource);

impl IDataSource for X11DataSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }

    /// `mimes()`.
    fn mimes(&self) -> Vec<String> {
        self.mime_types.get()
    }

    /// `send(mime, fd)`.
    fn send(&self, _mime: &str, _fd: FileDescriptor) {
        // no-op
    }

    /// `accepted(mime)`.
    fn accepted(&self, _mime: &str) {
        // no-op
    }

    /// `cancelled()`.
    fn cancelled(&self) {
        self.dnd_success.set(false);
        self.dropped.set(false);
    }

    /// Returns whether it has dnd.
    fn has_dnd(&self) -> bool {
        self.dnd.get()
    }

    fn dnd_done(&self) -> bool {
        self.dropped.get()
    }

    /// `error(code, msg)`.
    fn error(&self, code: u32, msg: &str) {
        log!(Err, "CX11DataSource error: code {} msg {}", code, msg);
        self.dnd_success.set(false);
        self.dropped.set(false);
    }

    /// Sends the dnd finished.
    fn send_dnd_finished(&self) {
        self.dnd_success.set(true);
    }

    /// `actions()`.
    fn actions(&self) -> u32 {
        self.supported_actions.get()
    }

    /// `type()`.
    fn type_(&self) -> DataSourceType {
        DataSourceType::X11
    }

    /// Sends the dnd drop performed.
    fn send_dnd_drop_performed(&self) {
        self.dropped.set(true);
    }

    /// Sends the dnd action.
    fn send_dnd_action(&self, _a: wayland::WlDataDeviceManagerDndAction) {
        // no-op
    }
}

/// The data device of the X11 side of drag and drop.
#[derive(Default)]
pub struct X11DataDevice {
    pub self_: Mut<Wp<X11DataDevice>>,

    last_surface: Mut<Wp<XWaylandSurface>>,
    last_offer: Mut<Wp<dyn IDataOffer>>,
    last_surface_coords: Mut<Vector2D>,
    last_time: Mut<u32>,
}

impl Object for X11DataDevice {}
hyperwm_utils::impl_castable!(X11DataDevice: dyn IDataDevice);

impl X11DataDevice {
    /// Sends the dnd event.
    fn send_dnd_event(&self, target_window: u32, type_: u32, data: [u32; 5]) {
        let event = xproto::ClientMessageEvent::new(32, target_window, type_, data);
        let wm = G_XWAYLAND.pin().wm.pin();
        let conn = wm.conn();
        conn.send_event(
            false,
            target_window,
            xproto::EventMask::NO_EVENT,
            (&event).into(),
        );
        conn.flush();
    }

    /// Returns the proxy window.
    fn get_proxy_window(&self, window: u32) -> u32 {
        let mut target_window = window;
        let wm = G_XWAYLAND.pin().wm.pin();
        let conn = wm.conn();
        let proxy_reply = conn.get_property(
            false, // `delete` is false
            window,
            x_atom("XdndProxy"),
            u32::from(xproto::AtomEnum::WINDOW),
            PROPERTY_OFFSET,
            PROPERTY_LENGTH,
        );

        let is_valid_property_reply = |reply: &Option<xproto::GetPropertyReply>| {
            reply.as_ref().is_some_and(|r| {
                r.type_ == u32::from(xproto::AtomEnum::WINDOW)
                    && r.format == PROPERTY_FORMAT_32BIT
                    && r.value.len() == 4
            })
        };

        if is_valid_property_reply(&proxy_reply) {
            let proxy_window = hyperwm_x11::icccm::values32(proxy_reply.as_ref().unwrap())[0];

            let proxy_verify_reply = conn.get_property(
                false,
                proxy_window,
                x_atom("XdndProxy"),
                u32::from(xproto::AtomEnum::WINDOW),
                PROPERTY_OFFSET,
                PROPERTY_LENGTH,
            );

            if is_valid_property_reply(&proxy_verify_reply) {
                let verify_window =
                    hyperwm_x11::icccm::values32(proxy_verify_reply.as_ref().unwrap())[0];
                if verify_window == proxy_window {
                    target_window = proxy_window;
                    log!(
                        Debug,
                        "Using XdndProxy window {:x} for window {:x}",
                        proxy_window,
                        window
                    );
                }
            }
        }

        target_window
    }

    /// Cleanups the state.
    fn cleanup_state(&self) {
        self.last_surface.reset();
        self.last_offer.reset();
        self.last_surface_coords.set(Vector2D::default());
        self.last_time.set(0);
    }

    pub fn force_cleanup_dnd(&self) {
        if let Some(offer) = self.last_offer.get().try_pin() {
            let source = offer.get_source();
            if source.valid() {
                source.send_dnd_finished();
                source.cancelled();
            }
        }

        {
            let wm = G_XWAYLAND.pin().wm.pin();
            let conn = wm.conn();
            conn.set_selection_owner(0, x_atom("XdndSelection"), 0);
            conn.flush();
        }

        self.cleanup_state();

        G_SEAT_MANAGER
            .pin()
            .set_pointer_focus(Sp::null(), &Vector2D::default());
        G_INPUT_MANAGER.pin().simulate_mouse_movement();
    }
}

impl IDataDevice for X11DataDevice {
    /// Returns the wayland.
    fn get_wayland(&self) -> Sp<WlDataDeviceResource> {
        Sp::null()
    }

    /// Returns the x11.
    fn get_x11(&self) -> Sp<X11DataDevice> {
        self.self_.lock()
    }

    /// Sends the data offer.
    fn send_data_offer(&self, _offer: Sp<dyn IDataOffer>) {
        // no-op, I don't think this has an X equiv
    }

    /// Sends the enter.
    fn send_enter(
        &self,
        _serial: u32,
        surf: Sp<WlSurfaceResource>,
        _local: &Vector2D,
        offer: Sp<dyn IDataOffer>,
    ) {
        let xsurf = G_XWAYLAND.pin().wm.pin().window_for_wayland(&surf);

        if !xsurf.valid() {
            log!(
                Err,
                "X11DataDevice::send_enter: No xwayland surface for destination"
            );
            return;
        }

        let source = offer.get_source();

        if !source.valid() {
            log!(Err, "X11DataDevice::send_enter: No source");
            return;
        }

        let mimes = source.mimes();
        let mut targets: Vec<u32> = Vec::with_capacity(mimes.len());
        for m in &mimes {
            targets.push(G_XWAYLAND.pin().wm.pin().mime_to_atom(m));
        }

        {
            let wm = G_XWAYLAND.pin().wm.pin();
            let conn = wm.conn();
            let dnd_window = wm.dnd_selection.window.get();
            conn.change_property32(
                dnd_window,
                x_atom("XdndTypeList"),
                u32::from(xproto::AtomEnum::ATOM),
                &targets,
            );

            conn.set_selection_owner(dnd_window, x_atom("XdndSelection"), 0);
            conn.flush();
        }

        let target_window = self.get_proxy_window(xsurf.x_id);

        let mut data = [0u32; 5];
        data[0] = G_XWAYLAND.pin().wm.pin().dnd_selection.window.get();
        data[1] = XDND_VERSION << 24;
        data[1] |= 1;

        self.send_dnd_event(target_window, x_atom("XdndEnter"), data);

        self.last_surface.set(xsurf.downgrade());
        self.last_offer.set(offer.downgrade());

        let desktop_surface = xsurf.surface.get().lock();
        if !desktop_surface.valid() {
            log!(Err, "X11DataDevice::send_enter: Non desktop x surface?!");
            self.last_surface_coords.set(Vector2D::default());
            return;
        }

        self.last_surface_coords.set(
            G_XWAYLAND_MANAGER
                .pin()
                .xwayland_to_wayland_coords(&xsurf.geometry.get().pos()),
        );
    }

    /// Sends the leave.
    fn send_leave(&self) {
        let Some(last_surface) = self.last_surface.get().try_pin() else {
            return;
        };

        let target_window = self.get_proxy_window(last_surface.x_id);

        let mut data = [0u32; 5];
        data[0] = G_XWAYLAND.pin().wm.pin().dnd_selection.window.get();

        self.send_dnd_event(target_window, x_atom("XdndLeave"), data);

        self.cleanup_state();
    }

    /// Sends the motion.
    fn send_motion(&self, time_ms: u32, local: &Vector2D) {
        let last_surface = self.last_surface.get().lock();
        let last_offer = self.last_offer.get().lock();
        if !last_surface.valid() || !last_offer.valid() || !last_offer.get_source().valid() {
            return;
        }

        let target_window = self.get_proxy_window(last_surface.x_id);

        let xcoords = G_XWAYLAND_MANAGER
            .pin()
            .wayland_to_xwayland_coords(&(self.last_surface_coords.get() + *local));
        let coords =
            ((xcoords.x as i32 as u32 & 0xffff) << 16) | (xcoords.y as i32 as u32 & 0xffff);

        let mut data = [0u32; 5];
        data[0] = G_XWAYLAND.pin().wm.pin().dnd_selection.window.get();
        data[2] = coords;
        data[3] = time_ms;
        data[4] = dnd_action_to_atom(last_offer.get_source().actions());

        self.send_dnd_event(target_window, x_atom("XdndPosition"), data);

        self.last_time.set(time_ms);
    }

    /// Sends the drop.
    fn send_drop(&self) {
        let last_surface = self.last_surface.get().lock();
        if !last_surface.valid() || !self.last_offer.get().valid() {
            log!(Err, "X11DataDevice::send_drop: No surface or offer");
            return;
        }

        let target_window = self.get_proxy_window(last_surface.x_id);

        let mut data = [0u32; 5];
        data[0] = G_XWAYLAND.pin().wm.pin().dnd_selection.window.get();
        data[2] = self.last_time.get();

        self.send_dnd_event(target_window, x_atom("XdndDrop"), data);

        self.cleanup_state();
    }

    /// Sends the selection.
    fn send_selection(&self, _offer: Sp<dyn IDataOffer>) {
        // no-op. Selection is done separately.
    }

    /// `type()`.
    fn type_(&self) -> DataSourceType {
        DataSourceType::X11
    }
}
