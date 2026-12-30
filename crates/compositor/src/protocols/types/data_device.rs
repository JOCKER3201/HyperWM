// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The data members shared by all data sources (`events`, `was_used`) are the base struct `DataSourceBase`; trait methods with a body are default methods delegating to `i_data_source_*_base` (docs/CONVENTIONS.md, section 6).
// - The X11 data offer and data device (what `get_x11` returns) live in `xwayland::dnd` and are re-exported here.

use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Sp};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::SignalT;

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::{WlDataDeviceResource, WlDataOfferResource};

/// The data source type values.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DataSourceType {
    #[default]
    Wayland = 0,
    X11,
}

/// The X11 data offer and data device.
pub use crate::xwayland::dnd::{X11DataDevice, X11DataOffer};

/// The signals emitted by the data source.
#[derive(Default)]
pub struct DataSourceEvents {
    pub destroy: SignalT<()>,
}

/// The data members of `IDataSource`.
#[derive(Default)]
pub struct DataSourceBase {
    pub events: DataSourceEvents,
    pub(crate) was_used: Mut<bool>,
}

/// The interface of i data source objects.
pub trait IDataSource: Castable {
    /// The embedded base.
    fn data_source_base(&self) -> &DataSourceBase;

    /// Returns the mimes.
    fn mimes(&self) -> Vec<String>;
    /// Sends the object state.
    fn send(&self, mime: &str, fd: FileDescriptor);
    /// Handles accepted.
    fn accepted(&self, mime: &str);
    /// Handles cancelled.
    fn cancelled(&self);
    /// Returns whether it has drag-and-drop.
    fn has_dnd(&self) -> bool {
        i_data_source_has_dnd_base(self)
    }
    /// Returns whether drag-and-drop done.
    fn dnd_done(&self) -> bool {
        i_data_source_dnd_done_base(self)
    }
    /// Sends the drag-and-drop finished event.
    fn send_dnd_finished(&self) {
        i_data_source_send_dnd_finished_base(self)
    }
    /// Returns whether used.
    fn used(&self) -> bool {
        i_data_source_used_base(self)
    }
    /// Marks the used.
    fn mark_used(&self) {
        i_data_source_mark_used_base(self)
    }
    /// Handles error.
    fn error(&self, code: u32, msg: &str);
    /// Returns the type.
    fn type_(&self) -> DataSourceType {
        i_data_source_type_base(self)
    }
    /// `actions` (`wl_data_device_manager.dnd_action`).
    fn actions(&self) -> u32 {
        i_data_source_actions_base(self)
    }
    /// Sends the drag-and-drop drop performed event.
    fn send_dnd_drop_performed(&self) {
        i_data_source_send_dnd_drop_performed_base(self)
    }
    /// Sends the drag-and-drop action event.
    fn send_dnd_action(&self, a: wayland::WlDataDeviceManagerDndAction) {
        i_data_source_send_dnd_action_base(self, a)
    }
}

/// Returns whether i data source has drag-and-drop base.
pub fn i_data_source_has_dnd_base(_this: &(impl IDataSource + ?Sized)) -> bool {
    false
}

/// Returns whether i data source drag-and-drop done base.
pub fn i_data_source_dnd_done_base(_this: &(impl IDataSource + ?Sized)) -> bool {
    false
}

/// Handles i data source send drag-and-drop finished base.
pub fn i_data_source_send_dnd_finished_base(_this: &(impl IDataSource + ?Sized)) {
    // empty
}

/// Returns whether i data source used base.
pub fn i_data_source_used_base(this: &(impl IDataSource + ?Sized)) -> bool {
    this.data_source_base().was_used.get()
}

/// Handles i data source mark used base.
pub fn i_data_source_mark_used_base(this: &(impl IDataSource + ?Sized)) {
    this.data_source_base().was_used.set(true);
}

/// Returns the i data source type base.
pub fn i_data_source_type_base(_this: &(impl IDataSource + ?Sized)) -> DataSourceType {
    DataSourceType::Wayland
}

/// Returns the i data source actions base.
pub fn i_data_source_actions_base(_this: &(impl IDataSource + ?Sized)) -> u32 {
    7 // all
}

/// Handles i data source send drag-and-drop drop performed base.
pub fn i_data_source_send_dnd_drop_performed_base(_this: &(impl IDataSource + ?Sized)) {
    // empty
}

/// Handles i data source send drag-and-drop action base.
pub fn i_data_source_send_dnd_action_base(
    this: &(impl IDataSource + ?Sized),
    a: wayland::WlDataDeviceManagerDndAction,
) {
    let _ = (this, a);
}

/// The interface of i data offer objects.
pub trait IDataOffer: Castable {
    /// Returns the type.
    fn type_(&self) -> DataSourceType;
    /// Returns the Wayland.
    fn get_wayland(&self) -> Sp<WlDataOfferResource>;
    /// Returns the X11.
    fn get_x11(&self) -> Sp<X11DataOffer>;
    /// Returns the source.
    fn get_source(&self) -> Sp<dyn IDataSource>;
    /// Marks the dead.
    fn mark_dead(&self) {
        i_data_offer_mark_dead_base(self)
    }
}

/// Handles i data offer mark dead base.
pub fn i_data_offer_mark_dead_base(_this: &(impl IDataOffer + ?Sized)) {
    // empty
}

/// The interface of i data device objects.
pub trait IDataDevice: Castable {
    /// Returns the Wayland.
    fn get_wayland(&self) -> Sp<WlDataDeviceResource>;
    /// Returns the X11.
    fn get_x11(&self) -> Sp<X11DataDevice>;
    /// Sends the data offer event.
    fn send_data_offer(&self, offer: Sp<dyn IDataOffer>);
    /// Sends the enter event.
    fn send_enter(
        &self,
        serial: u32,
        surf: Sp<WlSurfaceResource>,
        local: &Vector2D,
        offer: Sp<dyn IDataOffer>,
    );
    /// Sends the leave event.
    fn send_leave(&self);
    /// Sends the motion event.
    fn send_motion(&self, time_ms: u32, local: &Vector2D);
    /// Sends the drop event.
    fn send_drop(&self);
    /// Sends the selection event.
    fn send_selection(&self, offer: Sp<dyn IDataOffer>);
    /// Returns the type.
    fn type_(&self) -> DataSourceType;
}
