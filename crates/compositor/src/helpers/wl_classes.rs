// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_backend::input::input::ISwitch;
use hyperwm_utils::memory::Wp;
use hyperwm_utils::signal::ListenerHandle;

/// The listeners of a switch device.
#[derive(Default)]
pub struct SwitchDeviceListeners {
    pub destroy: ListenerHandle,
    pub fire: ListenerHandle,
}

/// A switch device (lid or tablet mode switch).
#[derive(Default)]
pub struct SwitchDevice {
    pub p_device: Wp<dyn ISwitch>,

    pub listeners: SwitchDeviceListeners,
}

impl PartialEq for SwitchDevice {
    fn eq(&self, other: &Self) -> bool {
        self.p_device == other.p_device
    }
}

// Added by input-core for the input manager's switch list (the input manager holds
// each entry in an `Sp`, which its listeners capture); its owner keeps it.
impl hyperwm_utils::memory::Object for SwitchDevice {}
