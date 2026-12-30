// HyperWM's tests of the focus state (src/desktop/state/focus_state.rs).
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// Expected values are read off the focus state. The seat, session lock,
// input and layout managers are the stage-2 contract stubs (docs/DESKTOP.md,
// section 3.1); these tests create no Socket2 event socket, XWayland manager
// or renderer (the compositor's startup does), so their calls do nothing.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::state::focus_state::*;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_utils::memory::{Sp, make_shared, make_unique};

/// Serves the options the focus state reads.
fn install_options(follow_focus: i64) -> HashMap<&'static str, ConfigSlotRef> {
    let slots: HashMap<&'static str, ConfigSlotRef> = HashMap::from([
        (
            "input:follow_mouse",
            ConfigSlot::shared(ConfigData::Int(1), false),
        ),
        (
            "input:special_fallthrough",
            ConfigSlot::shared(ConfigData::Int(0), false),
        ),
        (
            "general:modal_parent_blocking",
            ConfigSlot::shared(ConfigData::Int(1), false),
        ),
        (
            "misc:on_focus_under_fullscreen",
            ConfigSlot::shared(ConfigData::Int(2), false),
        ),
        (
            "scrolling:follow_focus",
            ConfigSlot::shared(ConfigData::Int(follow_focus), false),
        ),
        // the options Monitor's constructor reads (added by outputs)
        (
            "render:cm_sdr_eotf",
            ConfigSlot::shared(ConfigData::String("default".to_string()), false),
        ),
        (
            "cursor:zoom_factor",
            ConfigSlot::shared(ConfigData::Float(1.0), false),
        ),
    ]);
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

fn install_managers() {
    G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
    G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
    G_INPUT_MANAGER.set(make_unique(InputManager::new()));
    G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
}

fn monitor(name: &str) -> MonitorSp {
    let m = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_string());
    m
}

#[test]
fn focus_reasons_are_the_documented_bits() {
    assert_eq!(FOCUS_REASON_UNKNOWN, 0);
    assert_eq!(FOCUS_REASON_FFM, 1);
    assert_eq!(FOCUS_REASON_CLICK, 1 << 4);
    // the click directions include the click bit
    assert_eq!(FOCUS_REASON_CLICK_DOWN, (1 << 5) | (1 << 4));
    assert_eq!(FOCUS_REASON_CLICK_UP, (1 << 6) | (1 << 4));
    assert_ne!(FOCUS_REASON_CLICK_DOWN & FOCUS_REASON_CLICK, 0);
    assert_eq!(FOCUS_REASON_OTHER, 1 << 18);
}

#[test]
fn hard_input_focus_reasons_follow_scrolling_follow_focus() {
    let _slots = install_options(0);
    for r in [
        FOCUS_REASON_NEW_WINDOW,
        FOCUS_REASON_KEYBIND,
        FOCUS_REASON_GHOSTS,
        FOCUS_REASON_DESKTOP_STATE_CHANGE,
        FOCUS_REASON_UNMAP_WINDOW_TILING,
        FOCUS_REASON_SWITCH_TO_WINDOW_HARD,
    ] {
        assert!(is_hard_input_focus_reason(r), "reason {r:#x}");
    }
    for r in [
        FOCUS_REASON_UNKNOWN,
        FOCUS_REASON_FFM,
        FOCUS_REASON_CLICK,
        FOCUS_REASON_CLICK_DOWN,
        FOCUS_REASON_CLICK_UP,
        FOCUS_REASON_SWITCH_TO_WINDOW_SOFT,
        FOCUS_REASON_UNMAP_WINDOW_FLOATING,
        FOCUS_REASON_OTHER,
    ] {
        assert!(!is_hard_input_focus_reason(r), "reason {r:#x}");
    }

    // with scrolling:follow_focus = 1 a released click is hard too
    let _slots = install_options(1);
    assert!(is_hard_input_focus_reason(FOCUS_REASON_CLICK_UP));
    assert!(!is_hard_input_focus_reason(FOCUS_REASON_CLICK_DOWN));
    assert!(!is_hard_input_focus_reason(FOCUS_REASON_CLICK));
}

#[test]
fn nothing_is_focused_at_first() {
    let state = focus_state();
    assert!(!state.monitor().valid());
    assert!(!state.window().valid());
    assert!(!state.surface().valid());
    assert!(!state.is_window_active(&Sp::null()));
    // the getter is a singleton
    assert!(focus_state() == state);
}

#[test]
fn monitor_focus_emits_focused_once_per_change() {
    let _slots = install_options(0);
    let focused: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let seen = focused.clone();
    let _l = bus()
        .events
        .monitor
        .focused
        .listen(move |m: &MonitorSp| seen.borrow_mut().push(m.name.get()));

    let a = monitor("A-1");
    let b = monitor("B-1");
    let state = focus_state();

    state.raw_monitor_focus(a.clone());
    assert!(state.monitor() == a);
    assert_eq!(*focused.borrow(), vec!["A-1".to_string()]);

    // the same monitor again: no event
    state.raw_monitor_focus(a.clone());
    assert_eq!(focused.borrow().len(), 1);

    state.raw_monitor_focus(b.clone());
    assert!(state.monitor() == b);
    assert_eq!(
        *focused.borrow(),
        vec!["A-1".to_string(), "B-1".to_string()]
    );

    // null resets without an event
    state.raw_monitor_focus(Sp::null());
    assert!(!state.monitor().valid());
    assert_eq!(focused.borrow().len(), 2);

    // a focused monitor is weak: it goes away with the monitor
    state.raw_monitor_focus(a.clone());
    drop(a);
    assert!(!state.monitor().valid());
}

#[test]
fn the_monitor_is_already_focused_when_the_event_fires() {
    // `monitor.focused` is emitted before the monitor is stored
    let _slots = install_options(0);
    let state = focus_state();
    let a = monitor("A-1");
    let stored_at_emit = Rc::new(Cell::new(true));
    let seen = stored_at_emit.clone();
    let _l = bus()
        .events
        .monitor
        .focused
        .listen(move |_| seen.set(focus_state().monitor().valid()));
    state.raw_monitor_focus(a.clone());
    assert!(!stored_at_emit.get());
    assert!(state.monitor() == a);
}

#[test]
fn unfocusing_without_a_focused_window_does_nothing() {
    let _slots = install_options(0);
    install_managers();

    let active = Rc::new(Cell::new(0));
    let seen = active.clone();
    let _l = bus()
        .events
        .window
        .active
        .listen(move |_| seen.set(seen.get() + 1));

    focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_KEYBIND);
    focus_state().full_window_focus(Sp::null(), FOCUS_REASON_KEYBIND, Sp::null(), false);
    assert_eq!(active.get(), 0);
    assert!(!focus_state().window().valid());
}

#[test]
fn a_null_surface_while_none_is_focused_is_a_no_op() {
    let _slots = install_options(0);
    install_managers();

    let focus_events = Rc::new(Cell::new(0));
    let seen = focus_events.clone();
    let _l = bus()
        .events
        .input
        .keyboard
        .focus
        .listen(move |_| seen.set(seen.get() + 1));

    // the seat's keyboard focus is already null: "Don't focus when already focused on this."
    focus_state().raw_surface_focus(Sp::null(), Sp::null());
    assert_eq!(focus_events.get(), 0);
}

#[test]
fn reset_window_focus_clears_window_and_surface() {
    let state = focus_state();
    state.reset_window_focus();
    assert!(!state.window().valid());
    assert!(!state.surface().valid());
}
