// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The data members of the base interface of a HID device live in `HidBase`, embedded by every device (docs/CONVENTIONS.md, section 6).

use std::collections::BTreeSet;

use hyperwm_utils::memory::{Castable, Mut};
use hyperwm_utils::signal::SignalT;

/// The HID capability type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HidCapabilityType {
    Keyboard = 1 << 0,
    Pointer = 1 << 1,
    Touch = 1 << 2,
    Tablet = 1 << 3,
}

/// The HID type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HidType {
    #[default]
    Unknown = 0,
    Pointer,
    Keyboard,
    Touch,
    Tablet,
    TabletTool,
    TabletPad,
}

/// The HID events.
#[derive(Default)]
pub struct HidEvents {
    pub destroy: SignalT<()>,
}

/// The data members of `IHID`.
#[derive(Default)]
pub struct HidBase {
    pub events: HidEvents,
    pub device_name: Mut<String>,
    pub config_name: Mut<String>,
    pub device_tags: Mut<BTreeSet<String>>,
}

/// The interface of a HID device. This could be a keyboard, a mouse,
/// or a touchscreen.
pub trait IHID: Castable {
    /// The embedded data members of `IHID`.
    fn hid_base(&self) -> &HidBase;

    /// The capabilities of the device.
    fn get_capabilities(&self) -> u32;

    /// The type of the device.
    fn get_type(&self) -> HidType {
        HidType::Unknown
    }
}
