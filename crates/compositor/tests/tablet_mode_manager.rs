// HyperWM test (fleet Desktop, unit session-managers):
// tablet mode (managers/tablet_mode_manager.rs, docs/DESKTOP.md section
// 4.10). Expected values come from HyperDE's script (`tablet_state`,
// `control_tablet`) and its test `test_tablet_mode_follows_the_switch_unless_held`
// (this project's code), and from the option `desktop:tablet_mode`
// (docs/DESKTOP.md section 5: auto 0, on 1, off 2).
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod desktop_state_support;
mod session_support;

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::tablet_mode_manager::{
    G_TABLET_MODE_MANAGER, TabletModeManager, TabletModeSetting, TabletModeState,
};
use session_support::SessionDesk as Desk;

/// The states the manager announced.
fn record(
    mgr: &TabletModeManager,
) -> (
    Rc<RefCell<Vec<TabletModeState>>>,
    hyperwm_utils::signal::ListenerHandle,
) {
    let states = Rc::new(RefCell::new(Vec::new()));
    let s = states.clone();
    let l = mgr
        .events
        .changed
        .listen(move |st| s.borrow_mut().push(*st));
    (states, l)
}

#[test]
fn tablet_mode_follows_the_switch_unless_held() {
    let _desk = Desk::new(&[]);
    let mgr = TabletModeManager::create();
    assert_eq!(
        mgr.state(),
        TabletModeState {
            mode: TabletModeSetting::Auto,
            switch_on: false,
            has_switch: false,
            active: false,
        }
    );

    // HyperDE's steps: (request, active, mode, switch).
    let steps: [(&str, bool, TabletModeSetting, bool); 5] = [
        ("switch-on", true, TabletModeSetting::Auto, true),
        ("off", false, TabletModeSetting::Off, true),
        ("auto", true, TabletModeSetting::Auto, true),
        ("switch-off", false, TabletModeSetting::Auto, false),
        ("on", true, TabletModeSetting::On, false),
    ];
    for (request, active, mode, switch) in steps {
        match request {
            "switch-on" => mgr.on_switch(true),
            "switch-off" => mgr.on_switch(false),
            "auto" => mgr.set_mode(TabletModeSetting::Auto),
            "on" => mgr.set_mode(TabletModeSetting::On),
            "off" => mgr.set_mode(TabletModeSetting::Off),
            _ => unreachable!(),
        }
        let state = mgr.state();
        assert_eq!(state.active, active, "{request}");
        assert!(mgr.active() == active);
        assert_eq!(state.mode, mode, "{request}");
        assert_eq!(state.switch_on, switch, "{request}");
        assert_eq!(state.mode.name(), ["auto", "on", "off"][mode as usize]);
    }
}

#[test]
fn the_setting_comes_from_desktop_tablet_mode_and_its_reloads() {
    let _desk = Desk::new(&[("desktop:tablet_mode", ConfigData::Int(1))]);
    let mgr = TabletModeManager::create();
    assert_eq!(mgr.state().mode, TabletModeSetting::On);
    assert!(mgr.state().active);

    assert_eq!(TabletModeSetting::from_option(0), TabletModeSetting::Auto);
    assert_eq!(TabletModeSetting::from_option(1), TabletModeSetting::On);
    assert_eq!(TabletModeSetting::from_option(2), TabletModeSetting::Off);
    assert_eq!(TabletModeSetting::from_option(7), TabletModeSetting::Auto);
    drop(mgr);

    // A reload reads the option again.
    let desk = Desk::new(&[("desktop:tablet_mode", ConfigData::Int(2))]);
    let mgr = TabletModeManager::create();
    assert_eq!(mgr.state().mode, TabletModeSetting::Off);
    mgr.on_switch(true);
    assert!(!mgr.state().active, "off holds tablet mode off");
    drop(desk);
    let _desk = Desk::new(&[("desktop:tablet_mode", ConfigData::Int(0))]);
    // the new desk's bus has no listener of the old manager; reload by hand
    mgr.reload_config();
    assert_eq!(mgr.state().mode, TabletModeSetting::Auto);
    assert!(mgr.state().active, "auto follows the switch that is on");
}

#[test]
fn config_reloaded_reloads_the_setting() {
    let _desk = Desk::new(&[("desktop:tablet_mode", ConfigData::Int(1))]);
    let mgr = TabletModeManager::create();
    let (states, _l) = record(&mgr);
    bus().events.config.reloaded.emit(());
    // unchanged: no event
    assert!(states.borrow().is_empty());
    mgr.set_mode(TabletModeSetting::Off);
    assert_eq!(states.borrow().len(), 1);
    bus().events.config.reloaded.emit(());
    assert_eq!(mgr.state().mode, TabletModeSetting::On);
    assert_eq!(states.borrow().len(), 2);
}

#[test]
fn the_switch_presence_and_the_last_one_going_away_ends_tablet_mode() {
    let _desk = Desk::new(&[]);
    let mgr = TabletModeManager::create();
    let (states, _l) = record(&mgr);

    // the input manager reports the presence after every switch it adds or removes
    mgr.set_has_switch(true);
    mgr.set_has_switch(true);
    assert!(mgr.state().has_switch);
    mgr.on_switch(true);
    assert!(mgr.state().active);

    // one of two switches goes away: a switch is still present, tablet mode holds
    mgr.set_has_switch(true);
    assert!(mgr.state().has_switch);
    assert!(mgr.state().active);

    // the last one: no switch reports tablet mode any more
    mgr.set_has_switch(false);
    assert!(!mgr.state().has_switch);
    assert!(!mgr.state().switch_on);
    assert!(!mgr.state().active);
    mgr.set_has_switch(false);
    assert!(!mgr.state().has_switch);

    // one event per change: has_switch, switch on, has_switch off with the
    // switch off (the repeated reports change nothing)
    let got: Vec<(bool, bool, bool)> = states
        .borrow()
        .iter()
        .map(|s| (s.has_switch, s.switch_on, s.active))
        .collect();
    assert_eq!(
        got,
        vec![
            (true, false, false),
            (true, true, true),
            (false, false, false)
        ]
    );
}

#[test]
fn the_global_manager_is_what_the_input_manager_calls() {
    let _desk = Desk::new(&[]);
    G_TABLET_MODE_MANAGER.set(TabletModeManager::create());
    G_TABLET_MODE_MANAGER.pin().set_has_switch(true);
    G_TABLET_MODE_MANAGER.pin().on_switch(true);
    assert!(G_TABLET_MODE_MANAGER.pin().active());
    G_TABLET_MODE_MANAGER.reset();
}
