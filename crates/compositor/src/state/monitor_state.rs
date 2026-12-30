// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `monitor_state()` returns an `Sp` to a thread-local tracker created on first use; the teardown's `reset_monitor_state()` drops it, after which a call creates a new tracker instead of dereferencing null.
// The constructor's listeners capture the tracker as a `Wp` (`make_shared_cyclic`).
// `add_output` adds a monitor for an output.
// The state of the default cursor warp check is held in thread-locals.
// The renderer is reached through `try_pin`; its calls are skipped without one (none is installed in tests).

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use hyperwm_backend::output::output::{IOutput, ScheduleFrameReason};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::desktop::desktop_types::MonitorSp;
use crate::event::event_bus::bus;
use crate::log;
use crate::macros::STRVAL_EMPTY;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::output::monitor::Monitor;
use crate::pointer::pointer_controller::pointer_controller;
use crate::pointer::pointer_manager;
use crate::protocols::color_management::PROTO_COLOR_MANAGEMENT;
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::MonitorId;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The listeners of the tracker.
#[derive(Default)]
struct MonitorStateTrackerListeners {
    monitor_added: ListenerHandle,
    monitor_removed: ListenerHandle,
    layout_changed: ListenerHandle,
}

/// Tracks the monitors.
pub struct MonitorStateTracker {
    real_monitors: Mut<Vec<MonitorSp>>,
    monitors: Mut<Vec<MonitorSp>>,

    monitor_id_map: Mut<HashMap<String, MonitorId>>,

    listeners: Mut<MonitorStateTrackerListeners>,
}

impl Object for MonitorStateTracker {}
hyperwm_utils::impl_castable!(MonitorStateTracker);

impl IMonitorStateTracker for MonitorStateTracker {
    fn all_monitors(&self) -> Vec<MonitorSp> {
        self.real_monitors.snapshot()
    }

    fn monitors(&self) -> Vec<MonitorSp> {
        self.monitors.snapshot()
    }
}

/// Checks the default cursor warp.
fn check_default_cursor_warp(monitor: &MonitorSp) {
    thread_local! {
        static PCURSORMONITOR: ConfigValue<String> = ConfigValue::new("cursor:default_monitor");
        static CURSOR_DEFAULT_DONE: Cell<bool> = const { Cell::new(false) };
        static FIRST_LAUNCH: Cell<bool> = const { Cell::new(true) };
    }

    let pos = monitor.middle();

    // by default, cursor should be set to first monitor detected
    // this is needed as a default if the monitor given in config above doesn't exist
    if FIRST_LAUNCH.with(Cell::get) {
        FIRST_LAUNCH.with(|f| f.set(false));
        pointer_controller().warp_to(pos, true);
        G_INPUT_MANAGER.pin().refocus(None);
        return;
    }

    let cursor_monitor = PCURSORMONITOR.with(|v| v.get());
    if !CURSOR_DEFAULT_DONE.with(Cell::get) && cursor_monitor != STRVAL_EMPTY {
        let pmonitor = monitor_state().query().config_string(&cursor_monitor).run();
        if pmonitor.valid() && pmonitor.id.get() == monitor.id.get() {
            CURSOR_DEFAULT_DONE.with(|d| d.set(true));
            pointer_controller().warp_to(pos, true);
            G_INPUT_MANAGER.pin().refocus(None);
            return;
        }
    }

    // modechange happened check if cursor is on that monitor and warp it to middle to not place it out of bounds if resolution changed.
    if monitor_state()
        .query()
        .vec(pointer_manager::mgr().pin().untransformed_position())
        .run()
        == *monitor
    {
        pointer_controller().warp_to(pos, true);
        G_INPUT_MANAGER.pin().refocus(None);
    }
}

impl MonitorStateTracker {
    /// Creates the tracker.
    pub fn new(this: &Wp<MonitorStateTracker>) -> MonitorStateTracker {
        let s = MonitorStateTracker {
            real_monitors: Mut::new(Vec::new()),
            monitors: Mut::new(Vec::new()),
            monitor_id_map: Mut::new(HashMap::new()),
            listeners: Mut::new(MonitorStateTrackerListeners::default()),
        };

        let t = this.clone();
        let monitor_added = bus().events.monitor.added.listen(move |m| {
            let this = t.pin();
            // HyperWM: a kiosk output is not a monitor of the desktop (docs/KIOSK.md section 3)
            if crate::kiosk::kiosk_manager::is_kiosk_output(m) {
                return;
            }
            if !this.monitors.any(|x| x == m) {
                this.monitors.push(m.clone());
            }
        });
        let t = this.clone();
        let monitor_removed = bus().events.monitor.removed.listen(move |m| {
            t.pin().monitors.erase_if(|x| x == m);
        });

        // keep track of mirrors
        let t = this.clone();
        let layout_changed = bus()
            .events
            .monitor
            .layout_changed
            .listen(move |_| t.pin().sync_active_monitors());

        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.monitor_added = monitor_added;
            l.monitor_removed = monitor_removed;
            l.layout_changed = layout_changed;
        }

        s
    }

    /// Adds enabled, non-mirror real monitors that
    /// aren't in `monitors()` yet.
    pub fn sync_active_monitors(&self) {
        self.monitors.clear();

        for rm in self.real_monitors.snapshot() {
            if !rm.enabled.get()
                || rm.is_mirror()
                // HyperWM: a kiosk output is not a monitor of the desktop (docs/KIOSK.md section 3)
                || crate::kiosk::kiosk_manager::is_kiosk_output(&rm)
            {
                continue;
            }

            self.monitors.push(rm);
        }
    }

    /// The next available monitor id for a name.
    fn get_next_available_monitor_id(&self, name: &str) -> MonitorId {
        // reuse ID if it's already in the map, and the monitor with that ID is not being used by another monitor
        let mapped = self.monitor_id_map.borrow().get(name).copied();
        if let Some(mapped) = mapped
            && !self.real_monitors.any(|m| m.id.get() == mapped)
        {
            return mapped;
        }

        // otherwise, find minimum available ID that is not in the map
        let mut used_ids = HashSet::new();
        for monitor in self.real_monitors.snapshot() {
            used_ids.insert(monitor.id.get());
        }

        let mut next_id: MonitorId = 0;
        while used_ids.contains(&next_id) {
            next_id += 1;
        }
        self.monitor_id_map
            .borrow_mut()
            .insert(name.to_string(), next_id);
        next_id
    }

    /// Adds a monitor.
    pub fn add(&self, mon: MonitorSp) {
        mon.id
            .set(self.get_next_available_monitor_id(&mon.name.get()));
        mon.self_.set(mon.downgrade());

        self.real_monitors.push(mon.clone());

        log!(
            Debug,
            "[MonitorStateTracker] New monitor: {}",
            mon.name.get()
        );

        bus().events.monitor.new_mon.emit(mon.clone());

        mon.on_connect(false);

        if !mon.enabled.get() {
            return;
        }

        // ready to process if we have a real monitor

        // HyperWM: a kiosk output is no monitor of the desktop: no cursor on it, no say in the desktop's frame rate (docs/KIOSK.md section 3)
        let kiosk = crate::kiosk::kiosk_manager::is_kiosk_output(&mon);

        if let Some(renderer) = G_RENDERER.try_pin()
            && !kiosk
        {
            let most_hz = renderer.most_hz_monitor();
            if (!most_hz.valid() || mon.refresh_rate.get() > most_hz.refresh_rate.get())
                && mon.enabled.get()
            {
                renderer.set_most_hz_monitor(mon.clone());
            }
        }

        monitor_rule_mgr().pin().schedule_reload();

        mon.schedule_frame_reason(ScheduleFrameReason::NewMonitor);

        if !kiosk {
            check_default_cursor_warp(&mon);
        }

        mon.update_surface_scale_transform_details();

        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_monitor(&mon);
        }
        // A monitor without a real output (tests) never connected and has no frame scheduler (changed by outputs).
        if let Some(frame_scheduler) = mon.frame_scheduler.try_pin() {
            frame_scheduler.on_frame();
        }

        if let Some(color_management) = PROTO_COLOR_MANAGEMENT.try_pin()
            && G_COMPOSITOR
                .pin()
                .should_change_preferred_image_description()
        {
            log!(
                Err,
                "FIXME: color management protocol is enabled, need a preferred image description id"
            );
            color_management.on_image_preferred_changed(0);
        }
    }

    /// Adds a monitor for an output.
    pub fn add_output(&self, output: Sp<dyn IOutput>) {
        self.add(make_shared(Monitor::new(output)));
    }

    /// Removes a monitor.
    pub fn remove(&self, mon: &MonitorSp) {
        self.real_monitors.erase_if(|m| m == mon);
        self.monitors.erase_if(|m| m == mon);

        bus().events.monitor.destroy_mon.emit(mon.clone());
    }

    /// The finish.
    pub fn finish(&self) {
        self.real_monitors.clear();
        self.monitors.clear();
    }
}

thread_local! {
    static MONITOR_STATE: RefCell<Sp<MonitorStateTracker>> = const { RefCell::new(Sp::null()) };
}

/// The monitor state tracker, created on first use.
pub fn monitor_state() -> Sp<MonitorStateTracker> {
    MONITOR_STATE.with(|s| {
        let existing = s.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let state = make_shared_cyclic(MonitorStateTracker::new);
        *s.borrow_mut() = state.clone();
        state
    })
}

/// Drops the tracker (the teardown).
pub fn reset_monitor_state() {
    let old = MONITOR_STATE.with(|s| std::mem::take(&mut *s.borrow_mut()));
    drop(old);
}

// Added by views for the layer surface's destructor; workspaces keeps or completes it.

/// The tracker if it exists, never created by
/// the call; null after the teardown's reset and while the thread's storage
/// is torn down.
pub fn monitor_state_if_alive() -> Sp<MonitorStateTracker> {
    MONITOR_STATE
        .try_with(|s| s.try_borrow().map(|s| s.clone()).unwrap_or_default())
        .unwrap_or_default()
}
