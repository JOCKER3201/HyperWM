// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The refresh flags (`PropRefreshProp`, `PropRefreshBits`) are hyperwm-config's (crates/config/src/supplementary/prop_refresher/prop_refresher.rs), re-exported here; this file holds `PropRefresher`.
// `refresher()` is the thread-local global slot filled on the first call.
// The members are `Mut` (the refresher is reached through the global).

use std::cell::Cell;

use hyperwm_config::shared::types::Float;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, make_unique};

pub use hyperwm_config::supplementary::prop_refresher::prop_refresher::*;

use crate::config::config_value::ConfigValue;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::desktop::rule::engine::rule_engine;
use crate::event::event_bus::bus;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// Schedules and runs the refreshes that option changes require.
pub struct PropRefresher {
    scheduled: Mut<bool>,
    /// 0 if no refresh event scheduled
    scheduled_refresh_seq: Mut<u64>,
    props_tripped: Mut<PropRefreshBits>,
}

impl Object for PropRefresher {}
hyperwm_utils::impl_castable!(PropRefresher);

impl Default for PropRefresher {
    fn default() -> Self {
        Self::new()
    }
}

impl PropRefresher {
    pub fn new() -> Self {
        Self {
            scheduled: Mut::new(false),
            scheduled_refresh_seq: Mut::new(0),
            props_tripped: Mut::new(0),
        }
    }

    pub fn schedule_refresh(&self, prop: PropRefreshBits) {
        self.props_tripped.set(self.props_tripped.get() | prop);

        if !self.scheduled.get() && G_EVENT_LOOP_MANAGER.valid() {
            let weak = refresher().downgrade();
            let seq = G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                let Some(this) = weak.try_pin() else {
                    return;
                };
                this.refresh_prop(true);
            });
            self.scheduled_refresh_seq.set(seq);

            self.scheduled.set(true);
        }
    }

    pub fn execute_scheduled_refresh_immediately(&self) -> i32 {
        if !self.scheduled.get() || self.scheduled_refresh_seq.get() == 0 {
            return 1;
        }

        G_EVENT_LOOP_MANAGER
            .pin()
            .remove_do_later(self.scheduled_refresh_seq.get());
        // The scheduled refresh sequence must be reset back to 0 during the `refresh_prop` call
        self.refresh_prop(false);
        0
    }

    /// The flags collected for the next refresh (for tests).
    pub fn props_tripped(&self) -> PropRefreshBits {
        self.props_tripped.get()
    }

    /// Whether a refresh is scheduled (for tests).
    pub fn scheduled(&self) -> bool {
        self.scheduled.get()
    }

    fn refresh_prop(&self, execd_as_scheduled: bool) {
        let pzoomfactor = ConfigValue::<Float>::new("cursor:zoom_factor");
        let pblurenabled = ConfigValue::<bool>::new("decoration:blur:enabled");

        let tripped = self.props_tripped.get();

        if tripped & REFRESH_INPUT_DEVICES != 0 {
            // The input manager exists once the compositor started; without it (tests of the configuration) there are no devices to configure.
            if G_INPUT_MANAGER.valid() {
                let im = G_INPUT_MANAGER.pin();
                im.set_keyboard_layout(); // update kb layout
                im.set_pointer_configs(); // update mouse cfgs
                im.set_touch_device_configs(hyperwm_utils::memory::Sp::null()); // update touch device cfgs
                im.set_tablet_configs(); // update tablets
                im.set_tablet_tool_configs(); // update tablettools
            }
        }

        if tripped & REFRESH_SCREEN_SHADER != 0 {
            // The renderer is reached through `try_pin` (none in tests of the configuration: nothing to reload).
            if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                renderer.reload_screen_shader.set(true);
                // The kiosk outputs are drawn through the same screen shader
                for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
                    if !m.valid() {
                        continue;
                    }

                    renderer.damage_monitor(&m);
                }
            }
        }

        if tripped & REFRESH_BLUR_FB != 0 {
            // The renderer is reached through `try_pin` (none in tests of the configuration: no provider to refresh).
            if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                renderer.refresh_blur_provider();
            }

            for m in monitor_state().monitors() {
                if !m.valid() {
                    continue;
                }

                m.resources().pin().refresh_blur_fb();

                if pblurenabled.get() {
                    m.blur_fb_dirty.set(true);
                    m.force_full_frames.set(2);
                    m.schedule_frame();
                }
            }
        }

        if tripped & REFRESH_WINDOW_STATES != 0 {
            rule_engine().update_all_rules();

            for w in crate::desktop::state::window_state::window_state().windows() {
                w.presentation().uncache_decorations();
            }

            for ws in crate::state::workspace::state::state().workspaces() {
                let Some(ws) = ws.try_pin() else {
                    continue;
                };

                ws.update_windows();
                ws.update_window_data();
                ws.update_window_decos();
            }

            crate::desktop::state::global_window_controller::global_window_controller()
                .update_all_windows_decorations();

            for m in monitor_state().monitors() {
                if !m.valid() {
                    continue;
                }

                m.force_full_frames.set(2);
                if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                    renderer.damage_monitor(&m);
                }
                m.schedule_frame();
            }
        }

        if tripped & REFRESH_MONITOR_STATES != 0 {
            let mgr = monitor_rule_mgr().pin();
            mgr.schedule_reload();
            mgr.ensure_vrr(None);

            for m in monitor_state().monitors() {
                if !m.valid() {
                    continue;
                }

                crate::layout::layout_manager::G_LAYOUT_MANAGER
                    .pin()
                    .recalculate_monitor(
                        m,
                        crate::layout::layout_manager::RecalculateMonitorReason::Unknown,
                    );
            }

            crate::state::workspace::placement_controller::placement_controller()
                .ensure_persistent_workspaces_present(
                    hyperwm_utils::memory::Sp::null(),
                    &|ws, mon, no_warp| {
                        crate::state::workspace::placement_controller::placement_controller()
                            .move_workspace_to_monitor(&ws, &mon, no_warp, true, true);
                    },
                );
        }

        if tripped & REFRESH_LAYOUTS != 0 {
            crate::layout::supplementary::workspace_algo_matcher::algo_matcher()
                .update_workspace_layouts();

            for m in monitor_state().monitors() {
                crate::layout::layout_manager::G_LAYOUT_MANAGER
                    .pin()
                    .recalculate_monitor(
                        m.clone(),
                        crate::layout::layout_manager::RecalculateMonitorReason::Unknown,
                    );
                if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                    renderer.damage_monitor(&m);
                }
            }
        }

        if tripped & REFRESH_CURSOR_ZOOMS != 0 {
            for m in monitor_state().monitors() {
                m.cursor_zoom.pin().assign(pzoomfactor.get());
                if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
                    renderer.damage_monitor(&m);
                }
            }
        }

        if tripped & REFRESH_CONFIG_WATCHER != 0 {
            // misc:disable_autoreload gates the configuration files' watcher
            if let Some(mgr) = crate::config::manager::LuaConfigManager::current() {
                mgr.update_autoreload();
            }
        }

        if tripped & REFRESH_GRADIENTS_GROUPBAR != 0 {
            crate::render::decorations::group_bar_decoration::refresh_group_bar_gradients();
        }

        self.scheduled.set(false);
        self.scheduled_refresh_seq.set(0);
        self.props_tripped.set(0);

        bus().events.config.props_refreshed.emit(execd_as_scheduled);
    }
}

global!(static REFRESHER: PropRefresher);

thread_local! {
    static REFRESHER_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn refresher() -> &'static Global<PropRefresher> {
    if !REFRESHER_MADE.with(|m| m.replace(true)) {
        REFRESHER.set(make_unique(PropRefresher::new()));
    }
    &REFRESHER
}
