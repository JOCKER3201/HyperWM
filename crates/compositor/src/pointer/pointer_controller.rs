// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// `pointer_controller()` is a thread-local `Sp` created on first use (docs/CONVENTIONS.md, section 5).

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, make_shared};

use crate::config::config_value::ConfigValue;
use crate::desktop::state::focus_state::focus_state;
use crate::pointer::pointer_manager;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The pointer controller.
#[derive(Default)]
pub struct PointerController {}

impl Object for PointerController {}
hyperwm_utils::impl_castable!(PointerController);

impl PointerController {
    /// Warps the pointer to `pos`; `force` also warps when `cursor:no_warps` is set (false by default).
    pub fn warp_to(&self, pos: Vector2D, force: bool) {
        let pnowarps = ConfigValue::<Integer>::new("cursor:no_warps");

        if pnowarps.get() != 0 && !force {
            let pmonitornew = monitor_state().query().vec(pos).run();
            focus_state().raw_monitor_focus(pmonitornew);
            return;
        }

        pointer_manager::mgr().pin().warp_to(pos);

        let pmonitornew = monitor_state().query().vec(pos).run();
        focus_state().raw_monitor_focus(pmonitornew);
    }
}

thread_local! {
    static CONTROLLER: Sp<PointerController> = make_shared(PointerController::default());
}

pub fn pointer_controller() -> Sp<PointerController> {
    CONTROLLER.with(|c| c.clone())
}
