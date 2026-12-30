// HyperWM test support (unit
// input-gestures-tablets-ime of fleet Desktop; docs/DESKTOP.md): the
// in-process compositor of the gesture, tablet and text input tests. A
// display with `G_COMPOSITOR` and the core protocols (surface_support), the
// event loop manager, the stage-2 managers (their current state), every
// option at its default with overrides, a monitor without an output with
// numbered workspaces, the pointer gestures and shortcut inhibit protocols,
// the gesture recognition, and a touch device that is a plain object (no
// device node is opened). Nothing touches the user's session,
// $XDG_RUNTIME_DIR or /tmp.

#![allow(dead_code, unused_imports)]

#[path = "../desktop_state_support/mod.rs"]
pub mod desktop_state_support;
#[path = "../surface_support/mod.rs"]
pub mod surface_support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

pub use desktop_state_support::{LoopFixture, backend_of, map, serve_options, test_window_on};
pub use surface_support::{Client, Env, create_surface};

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::desktop::state::fading_out_state::fading_out_state;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::devices::i_hid::{HidBase, HidType, IHID};
use hyperwm_compositor::devices::i_touch::{
    ITouch, TouchBase, i_touch_get_capabilities_base, i_touch_get_type_base,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::gesture_recognition::{
    G_GESTURE_RECOGNITION, GestureRecognition,
};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::input::trackpad::trackpad_gestures::trackpad_gestures;
use hyperwm_compositor::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::pointer::pointer_manager::{self, PointerManager};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::pointer_gestures::{
    PROTO_POINTER_GESTURES, PointerGesturesProtocol,
};
use hyperwm_compositor::protocols::shortcuts_inhibit::{
    KeyboardShortcutsInhibitProtocol, PROTO_SHORTCUTS_INHIBIT,
};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_compositor::state::workspace::target::Target;
use hyperwm_compositor::workspace::abstract_workspace::{
    WorkspaceId, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_protocols as server;
use hyperwm_test_client::client::wayland::CcWlCompositor;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Wp, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
};
use hyperwm_utils::upcast;

/// A touch device without a backend device (a plain object: no device node).
pub struct TestTouch {
    pub hid: HidBase,
    pub touch: TouchBase,
}

impl Object for TestTouch {}
hyperwm_utils::impl_castable!(TestTouch: dyn ITouch, dyn IHID);

impl IHID for TestTouch {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        i_touch_get_capabilities_base(self)
    }
    fn get_type(&self) -> HidType {
        i_touch_get_type_base(self)
    }
}

impl ITouch for TestTouch {
    fn touch_base(&self) -> &TouchBase {
        &self.touch
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::ITouch> {
        Sp::null()
    }
}

/// A touch device bound to the output `bound` ("" for the focused monitor).
pub fn test_touch(bound: &str) -> Sp<dyn ITouch> {
    let t = make_shared(TestTouch {
        hid: HidBase::default(),
        touch: TouchBase::default(),
    });
    t.touch.bound_output.set(bound.to_string());
    let t: Sp<dyn ITouch> = upcast!(t, dyn ITouch);
    t.touch_base().self_.set(t.downgrade());
    t
}

/// A numbered workspace target.
pub fn numbered_target(id: u32) -> Target {
    Target {
        id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(id))),
        address: id.to_string(),
        display_name: id.to_string(),
        type_: WorkspaceType::Normal,
    }
}

/// The in-process compositor of these tests.
pub struct Desk {
    pub env: Env,
    pub client: Client,
    pub compositor: Sp<CcWlCompositor>,
    pub lp: LoopFixture,
    pub options: HashMap<String, ConfigSlotRef>,
    pub monitor: MonitorSp,
    /// The monitor's workspaces 1 and 2 (1 active).
    pub workspaces: Vec<WorkspaceSp>,
}

impl Desk {
    pub fn new() -> Desk {
        Desk::with_options(&[])
    }

    pub fn with_options(overrides: &[(&'static str, ConfigData)]) -> Desk {
        let env = Env::new();
        let options = serve_options(overrides);
        let lp = LoopFixture::new();

        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));

        window_tracker();
        workspace_tracker();
        window_state();
        layer_state();
        fading_out_state();
        other_view_state();
        view_state();

        PROTO_SEAT.set(make_unique_cyclic(|this| {
            WlSeatProtocol::new(this, &server::wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
        }));
        PROTO_POINTER_GESTURES.set(make_unique_cyclic(|this| {
            PointerGesturesProtocol::new(
                this,
                &server::pointer_gestures_unstable_v1::ZWP_POINTER_GESTURES_V1_INTERFACE,
                3,
                "PointerGestures",
            )
        }));
        PROTO_SHORTCUTS_INHIBIT.set(make_unique_cyclic(|this| {
            KeyboardShortcutsInhibitProtocol::new(
                this,
                &server::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
                1,
                "ShortcutsInhibit",
            )
        }));

        let monitor = make_shared(Monitor::new(Sp::null()));
        monitor.self_.set(monitor.downgrade());
        monitor.name.set("A-1".to_string());
        monitor.position.set(Vector2D::new(0.0, 0.0));
        monitor.size.set(Vector2D::new(1920.0, 1080.0));
        monitor_state().add(monitor.clone());
        monitor.enabled.set(true);
        bus().events.monitor.added.emit(monitor.clone());

        // the lifecycle policy gives a connected monitor workspace 1
        let mut ws1 = monitor.active_workspace.get();
        if !ws1.valid() {
            ws1 = state().create(&numbered_target(1), monitor.clone(), true);
            ws1.set_visible(true);
            monitor.active_workspace.set(ws1.clone());
        }
        let ws2 = state().create(&numbered_target(2), monitor.clone(), true);
        focus_state().raw_monitor_focus(monitor.clone());

        G_GESTURE_RECOGNITION.set(make_unique(GestureRecognition::new()));

        let client = env.connect();
        let compositor = client.compositor();
        Desk {
            env,
            client,
            compositor,
            lp,
            options,
            monitor,
            workspaces: vec![ws1, ws2],
        }
    }

    /// Sets an option for the rest of the test.
    pub fn set_option(&self, name: &str, data: ConfigData) {
        let slot = self
            .options
            .get(name)
            .unwrap_or_else(|| panic!("no option {name}"));
        slot.set_data(data);
    }

    /// A window with a real surface of the test client, mapped, at `b`.
    pub fn window(&self, app_id: &str, b: CBox) -> WindowSp {
        let (surface, server) = create_surface(&self.env, &self.client, &self.compositor);
        std::mem::forget(surface);
        let w = test_window_on(app_id, app_id, None, server);
        map(&w);
        w.geometric
            .position_animation()
            .pin()
            .set_value_and_warp(b.pos());
        w.geometric
            .size_animation()
            .pin()
            .set_value_and_warp(b.size());
        w
    }
}

impl Drop for Desk {
    fn drop(&mut self) {
        hyperwm_compositor::embed::registration::stop_shell();
        G_GESTURE_RECOGNITION.reset();
        if let Some(tg) = trackpad_gestures().try_pin() {
            tg.clear_gestures();
            tg.set_builtin_bindings(false, false, false);
            tg.clear_active();
            tg.set_route_observer(None);
        }
        if let Some(swipe) = unified_workspace_swipe().try_pin() {
            swipe.abandon();
        }
        hyperwm_compositor::managers::input::trackpad::gestures::close_gesture::clear_close_timers(
        );
        self.workspaces.clear();
        state().clear();
        window_state().clear();
        layer_state().clear();
        fading_out_state().clear();
        other_view_state().clear();
        monitor_state().finish();
        reset_monitor_state();
        PROTO_SHORTCUTS_INHIBIT.reset();
        PROTO_POINTER_GESTURES.reset();
        PROTO_SEAT.reset();
        pointer_manager::mgr().reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

/// Milliseconds as the recognisers' time.
pub fn ms(t: u64) -> Duration {
    Duration::from_millis(t)
}
