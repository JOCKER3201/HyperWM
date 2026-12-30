// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of the fullscreen controller and handler
// (src/managers/fullscreen/fullscreen_controller.rs and
// src/managers/fullscreen/handler). They run on real windows on the dwindle layout, whose fullscreen
// handlers are the mode algorithm's default handler (FULLSCREEN_HANDLER_DEFAULT)
// for the tiled and the floating algorithm.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// Expected values come from the controller and the handler and the option defaults
// of src/config/values on the 1920x1080 test monitor:
// gaps_out 20 (work area 20,20 1880x1040), binds:allow_pin_fullscreen off,
// render:direct_scanout off, and the window rule sync_fullscreen's default
// (true).

mod layout_support;

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
use hyperwm_compositor::desktop::view::window::window::WindowState;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenModes, FullscreenMutationContext,
};
use hyperwm_compositor::managers::fullscreen::handler::fullscreen_handler::{
    DefaultFullscreenHandler, FULLSCREEN_HANDLER_DEFAULT, FULLSCREEN_HANDLER_LAYOUT,
    FULLSCREEN_HANDLER_NONE, FULLSCREEN_HANDLER_SCROLLING, FullscreenRequest,
    FullscreenRequestResult, IFullscreenHandler,
};
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;
use layout_support::*;

/// The test monitor's logical box.
const MONITOR_BOX: CBox = CBox::new(0.0, 0.0, 1920.0, 1080.0);

fn dwindle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("dwindle", overrides)
}

fn modes(internal: FullscreenMode, client: FullscreenMode) -> FullscreenModes {
    FullscreenModes { internal, client }
}

/// `window.fullscreen` events, as the windows they name.
fn record_fullscreen_events() -> (Rc<RefCell<Vec<WindowSp>>>, ListenerHandle) {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    let listener = bus()
        .events
        .window
        .fullscreen
        .listen(move |w: &WindowSp| s.borrow_mut().push(w.clone()));
    (seen, listener)
}

/// A floating window of 300x200, mapped.
fn open_floating(d: &LayoutDesktop) -> WindowSp {
    let f = d.window("org.example.Float", "float");
    f.window_target().set_floating_initial(true);
    backend_of(&f)
        .geometry
        .set(CBox::new(0.0, 0.0, 300.0, 200.0));
    map(&f);
    d.windows.borrow_mut().push(f.clone());
    f
}

/// The default fullscreen handler of the workspace's tiled algorithm (held
/// by the algorithm in an `Up`, so reached through `pin()`).
fn tiled_default_handler(d: &LayoutDesktop) -> Wp<dyn IFullscreenHandler> {
    let tiled = d.algorithm().tiled_algo().pin();
    tiled
        .mode_algorithm_base()
        .default_fullscreen_handler
        .downgrade()
}

#[test]
fn fullscreen_a_tiled_window_covers_the_monitor() {
    let d = dwindle(&[]);
    let a = d.open("a");
    let b = d.open("b");
    let (events, _l) = record_fullscreen_events();
    let fs = controller();

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);

    // sync_fullscreen (on by default): the client mode follows the internal one
    assert!(fs.is_fullscreen(&b));
    assert!(fs.is_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen)));
    assert!(!fs.is_fullscreen_mode(&b, Some(FullscreenMode::Maximized)));
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Fullscreen, FullscreenMode::Fullscreen)
    );
    assert!(!fs.is_fullscreen(&a));
    assert_eq!(fs.get_fullscreen_modes(&a), FullscreenModes::default());

    // dwindle has no fullscreen of its own: the default handler
    assert_eq!(
        fs.get_fullscreen_handler_name(&b),
        FULLSCREEN_HANDLER_DEFAULT
    );
    assert_eq!(fs.get_fullscreen_handler_name_as_string(&b), "default");
    assert!(!fs.layout_managed_fs(&b));
    assert_eq!(
        fs.get_fullscreen_handler_name(&a),
        FULLSCREEN_HANDLER_DEFAULT
    );

    // the workspace and the monitor have it
    assert!(fs.has_fullscreen_workspace(&d.workspace, true));
    assert!(fs.get_fullscreen_window_workspace(&d.workspace, true) == b);
    assert_eq!(
        fs.get_fullscreen_modes_workspace(&d.workspace, true),
        modes(FullscreenMode::Fullscreen, FullscreenMode::Fullscreen)
    );
    assert!(fs.has_fullscreen_monitor(&d.monitor, true));
    assert!(fs.get_fullscreen_window_monitor(&d.monitor, true) == b);
    assert_eq!(
        fs.get_fullscreen_modes_monitor(&d.monitor, true).internal,
        FullscreenMode::Fullscreen
    );

    // set_target_size_and_position: the monitor's logical box
    assert_box(target_box(&b), MONITOR_BOX);
    // the client is told (set_window_fullscreen_mode_client)
    assert_eq!(backend_of(&b).fullscreen.borrow().last(), Some(&true));
    // set_no_members_above_fullscreen: the other window is not allowed over it
    assert!(!a.fullscreen_policy().allowed_over_fullscreen());
    // one window.fullscreen event
    assert_eq!(events.borrow().len(), 1);
    assert!(events.borrow()[0] == b);
    // the handler holds the target
    let handler = tiled_default_handler(&d);
    assert!(handler.pin().is_fullscreen(target(&b), None, Some(true)));
    assert!(handler.pin().get_fullscreen(Some(true)) == target(&b));
    // nothing is queued once the position is set
    assert!(!fs.window_pos_setting_queued());

    // back: tiled again, the other window allowed again
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::None), None, None);
    assert!(!fs.is_fullscreen(&b));
    assert_eq!(fs.get_fullscreen_modes(&b), FullscreenModes::default());
    assert!(!fs.has_fullscreen_workspace(&d.workspace, true));
    assert!(
        fs.get_fullscreen_window_workspace(&d.workspace, true)
            .is_null()
    );
    assert!(!fs.has_fullscreen_monitor(&d.monitor, true));
    assert!(fs.get_fullscreen_window_monitor(&d.monitor, true).is_null());
    assert_box(target_box(&b), bx(20.0, 20.0, 940.0, 1040.0));
    assert_eq!(backend_of(&b).fullscreen.borrow().last(), Some(&false));
    assert!(a.fullscreen_policy().allowed_over_fullscreen());
    assert_eq!(events.borrow().len(), 2);
    // sync_fullscreen_targets dropped the entry with both modes off
    assert!(!handler.pin().is_fullscreen(target(&b), None, Some(true)));
    assert!(handler.pin().get_fullscreen(Some(true)).is_null());
}

#[test]
fn maximized_takes_the_work_area_and_does_not_count_for_the_monitor() {
    let d = dwindle(&[]);
    let _a = d.open("a");
    let b = d.open("b");
    let fs = controller();

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Maximized), None, None);

    assert!(fs.is_fullscreen(&b));
    assert!(fs.is_fullscreen_mode(&b, Some(FullscreenMode::Maximized)));
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Maximized, FullscreenMode::Maximized)
    );
    // the work area (the space's work area), not the monitor
    assert_box(target_box(&b), WORK_AREA);
    // a maximized client is not fullscreen to the client
    assert_eq!(backend_of(&b).fullscreen.borrow().last(), Some(&false));

    // the workspace has a fullscreen window, the monitor only counts FSMODE_FULLSCREEN
    assert!(fs.has_fullscreen_workspace(&d.workspace, true));
    assert!(fs.get_fullscreen_window_workspace(&d.workspace, true) == b);
    assert!(!fs.has_fullscreen_monitor(&d.monitor, true));
    assert!(fs.get_fullscreen_window_monitor(&d.monitor, true).is_null());
    // get_fullscreen_modes(monitor) is the active workspace's modes
    assert_eq!(
        fs.get_fullscreen_modes_monitor(&d.monitor, true).internal,
        FullscreenMode::Maximized
    );

    // maximized to fullscreen in one call: the client mode follows
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Fullscreen, FullscreenMode::Fullscreen)
    );
    assert_box(target_box(&b), MONITOR_BOX);
    assert!(fs.has_fullscreen_monitor(&d.monitor, true));
}

#[test]
fn the_default_handler_keeps_one_fullscreen_window_per_workspace() {
    let d = dwindle(&[]);
    let a = d.open("a");
    let b = d.open("b");
    let fs = controller();

    fs.set_fullscreen_mode(&a, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fs.get_fullscreen_window_workspace(&d.workspace, true) == a);

    // "Layout FS handling allows for layering a floating FS window ontop of a
    // tiled one. Default does not.": A leaves fullscreen for B
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fs.is_fullscreen(&b));
    assert!(!fs.is_fullscreen(&a));
    assert_eq!(fs.get_fullscreen_modes(&a), FullscreenModes::default());
    assert!(fs.get_fullscreen_window_workspace(&d.workspace, true) == b);
    assert_eq!(backend_of(&a).fullscreen.borrow().last(), Some(&false));
    assert_eq!(backend_of(&b).fullscreen.borrow().last(), Some(&true));
}

#[test]
fn setting_the_same_mode_again_changes_nothing() {
    let d = dwindle(&[]);
    let b = d.open("b");
    let (events, _l) = record_fullscreen_events();
    let fs = controller();

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    let told = backend_of(&b).fullscreen.borrow().len();
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    // the modes are already there: no state change, no event, the client is not told again
    assert_eq!(events.borrow().len(), 1);
    assert_eq!(backend_of(&b).fullscreen.borrow().len(), told);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Fullscreen, FullscreenMode::Fullscreen)
    );

    // unset modes keep the old ones
    fs.set_fullscreen_mode(&b, None, None, None);
    assert_eq!(events.borrow().len(), 1);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Fullscreen, FullscreenMode::Fullscreen)
    );
}

#[test]
fn without_sync_the_client_mode_is_its_own() {
    let d = dwindle(&[]);
    let b = d.open("b");
    let fs = controller();
    // the syncfullscreen window rule set to false
    b.rule_applicator
        .sync_fullscreen()
        .borrow_mut()
        .set(false, OverridePriority::WindowRule);

    // the client fullscreen alone: the window keeps its tile
    fs.set_fullscreen_mode(&b, None, Some(FullscreenMode::Fullscreen), None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::None, FullscreenMode::Fullscreen)
    );
    assert!(!fs.is_fullscreen(&b));
    assert!(!fs.has_fullscreen_workspace(&d.workspace, true));
    assert_eq!(backend_of(&b).fullscreen.borrow().last(), Some(&true));
    assert_box(target_box(&b), WORK_AREA);
    // a client mode makes the default handler the window's handler
    assert_eq!(
        fs.get_fullscreen_handler_name(&b),
        FULLSCREEN_HANDLER_DEFAULT
    );

    // the internal mode alone keeps the client's
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Maximized), None, None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Maximized, FullscreenMode::Fullscreen)
    );
    assert_box(target_box(&b), WORK_AREA);

    // and back to nothing
    fs.set_fullscreen_mode(
        &b,
        Some(FullscreenMode::None),
        Some(FullscreenMode::None),
        None,
    );
    assert_eq!(fs.get_fullscreen_modes(&b), FullscreenModes::default());
    assert_eq!(backend_of(&b).fullscreen.borrow().last(), Some(&false));
}

#[test]
fn client_fullscreen_from_maximized_restores_maximized_afterwards() {
    let d = dwindle(&[]);
    let b = d.open("b");
    let fs = controller();

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Maximized), None, None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Maximized, FullscreenMode::Maximized)
    );

    // a client fullscreen request on a maximized window: remembered
    // (set_restore_client_maximized), and synced to the internal mode
    fs.set_fullscreen_mode(&b, None, Some(FullscreenMode::Fullscreen), None);
    assert!(b.fullscreen_policy().restore_client_maximized());
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Fullscreen, FullscreenMode::Fullscreen)
    );
    assert_box(target_box(&b), MONITOR_BOX);

    // the client leaves fullscreen: it is maximized again, the flag is spent
    fs.set_fullscreen_mode(&b, None, Some(FullscreenMode::None), None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Maximized, FullscreenMode::Maximized)
    );
    assert!(!b.fullscreen_policy().restore_client_maximized());
    assert_box(target_box(&b), WORK_AREA);
}

#[test]
fn without_sync_a_client_request_from_maximized_drops_the_internal_mode() {
    let d = dwindle(&[]);
    let b = d.open("b");
    let fs = controller();
    b.rule_applicator
        .sync_fullscreen()
        .borrow_mut()
        .set(false, OverridePriority::WindowRule);

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Maximized), None, None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Maximized, FullscreenMode::None)
    );

    // the unset internal mode is FSMODE_NONE in this branch of set_fullscreen_mode;
    // the window is no longer fullscreen internally, so the remembered
    // maximized state is dropped at the end
    fs.set_fullscreen_mode(&b, None, Some(FullscreenMode::Fullscreen), None);
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::None, FullscreenMode::Fullscreen)
    );
    assert!(!b.fullscreen_policy().restore_client_maximized());
}

#[test]
fn a_transfer_moves_the_internal_mode_only() {
    let d = dwindle(&[]);
    let b = d.open("b");
    let fs = controller();
    b.fullscreen_policy().expect_maximize_echo();

    fs.set_fullscreen_mode_full(
        &b,
        Some(FullscreenMode::Fullscreen),
        None,
        None,
        FullscreenMutationContext::Transfer,
    );

    // FULLSCREEN_MUTATION_TRANSFER: no sync, the expected echo is cleared
    assert_eq!(
        fs.get_fullscreen_modes(&b),
        modes(FullscreenMode::Fullscreen, FullscreenMode::None)
    );
    assert!(!b.fullscreen_policy().consume_expected_maximize_echo(true));
    assert_box(target_box(&b), MONITOR_BOX);
}

#[test]
fn leaving_fullscreen_of_a_tiled_window_expects_the_maximize_echo() {
    let d = dwindle(&[]);
    let b = d.open("b");
    let fs = controller();

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::None), None, None);
    // "Swallow the set_maximized echo clients send after fullscreen exit."
    assert!(b.fullscreen_policy().consume_expected_maximize_echo(true));
}

#[test]
fn a_floating_window_returns_to_its_box() {
    let d = dwindle(&[]);
    let _a = d.open("a");
    let f = open_floating(&d);
    let fs = controller();
    assert!(f.is_floating());
    let before = target_box(&f);
    assert_eq!(
        before.size(),
        hyperwm_utils::math::Vector2D::new(300.0, 200.0)
    );

    fs.set_fullscreen_mode(&f, Some(FullscreenMode::Fullscreen), None, None);
    // the floating algorithm's handler is the default handler too
    assert_eq!(
        fs.get_fullscreen_handler_name(&f),
        FULLSCREEN_HANDLER_DEFAULT
    );
    assert!(fs.is_fullscreen(&f));
    assert_box(target_box(&f), MONITOR_BOX);
    assert!(fs.get_fullscreen_window_workspace(&d.workspace, true) == f);

    // out of fullscreen the floating algorithm recenters it: back to its box
    fs.set_fullscreen_mode(&f, Some(FullscreenMode::None), None, None);
    assert!(!fs.is_fullscreen(&f));
    assert_box(target_box(&f), before);
}

#[test]
fn a_pinned_window_needs_allow_pin_fullscreen() {
    // binds:allow_pin_fullscreen off: a pinned window cannot go fullscreen
    let d = dwindle(&[]);
    let f = open_floating(&d);
    let fs = controller();
    f.state.set(f.state.get() | WindowState::PINNED);
    fs.set_fullscreen_mode(&f, Some(FullscreenMode::Fullscreen), None, None);
    assert!(!fs.is_fullscreen(&f));
    assert!((f.state.get() & WindowState::PINNED).any());
    assert!(!f.fullscreen_policy().pin_fullscreened());
}

#[test]
fn allow_pin_fullscreen_unpins_and_pins_again() {
    let d = dwindle(&[("binds:allow_pin_fullscreen", ConfigData::Bool(true))]);
    let f = open_floating(&d);
    let fs = controller();
    f.state.set(f.state.get() | WindowState::PINNED);

    fs.set_fullscreen_mode(&f, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fs.is_fullscreen(&f));
    assert!(!(f.state.get() & WindowState::PINNED).any());
    assert!(f.fullscreen_policy().pin_fullscreened());

    fs.set_fullscreen_mode(&f, Some(FullscreenMode::None), None, None);
    assert!(!fs.is_fullscreen(&f));
    assert!((f.state.get() & WindowState::PINNED).any());
    assert!(!f.fullscreen_policy().pin_fullscreened());
}

#[test]
fn a_workspace_on_another_monitor_has_its_own_fullscreen() {
    let d = dwindle(&[]);
    let a = d.open("a");
    let (m2, ws2) = d.second_monitor(1, "HEADLESS-2", v(1920.0, 0.0), v(1280.0, 720.0), 2);
    let fs = controller();

    fs.set_fullscreen_mode(&a, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fs.has_fullscreen_monitor(&d.monitor, true));
    // the other monitor's active workspace has none
    assert!(!fs.has_fullscreen_workspace(&ws2, true));
    assert!(!fs.has_fullscreen_monitor(&m2, true));
    assert!(fs.get_fullscreen_window_monitor(&m2, true).is_null());
    assert_eq!(
        fs.get_fullscreen_modes_monitor(&m2, true),
        FullscreenModes::default()
    );
}

#[test]
fn nothing_answers_for_no_window_workspace_or_monitor() {
    let d = dwindle(&[]);
    let fs = controller();
    let none = WindowSp::null();

    assert!(!fs.is_fullscreen(&none));
    assert_eq!(fs.get_fullscreen_modes(&none), FullscreenModes::default());
    assert!(!fs.layout_managed_fs(&none));
    assert_eq!(
        fs.get_fullscreen_handler_name(&none),
        FULLSCREEN_HANDLER_NONE
    );
    assert_eq!(fs.get_fullscreen_handler_name_as_string(&none), "unknown");
    // a null window is ignored
    fs.set_fullscreen_mode(&none, Some(FullscreenMode::Fullscreen), None, None);

    let no_ws = hyperwm_compositor::desktop::desktop_types::WorkspaceSp::null();
    assert!(!fs.has_fullscreen_workspace(&no_ws, true));
    assert!(fs.get_fullscreen_window_workspace(&no_ws, true).is_null());
    assert_eq!(
        fs.get_fullscreen_modes_workspace(&no_ws, true),
        FullscreenModes::default()
    );

    let no_mon = hyperwm_compositor::desktop::desktop_types::MonitorSp::null();
    assert!(!fs.has_fullscreen_monitor(&no_mon, true));
    assert!(fs.get_fullscreen_window_monitor(&no_mon, true).is_null());
    assert_eq!(
        fs.get_fullscreen_modes_monitor(&no_mon, true),
        FullscreenModes::default()
    );

    // a monitor without an active workspace
    let bare = test_monitor("BARE-1", v(0.0, 2000.0), v(800.0, 600.0));
    assert!(!fs.has_fullscreen_monitor(&bare, true));
    assert!(fs.get_fullscreen_window_monitor(&bare, true).is_null());

    // a window on no workspace has no handler
    let w = d.window("org.example.Unmapped", "unmapped");
    d.windows.borrow_mut().push(w.clone());
    w.workspace
        .set(hyperwm_compositor::desktop::desktop_types::WorkspaceSp::null());
    assert!(!fs.is_fullscreen(&w));
    assert_eq!(fs.get_fullscreen_modes(&w), FullscreenModes::default());
    assert_eq!(fs.get_fullscreen_handler_name(&w), FULLSCREEN_HANDLER_NONE);
    assert_eq!(fs.get_fullscreen_handler_name_as_string(&w), "unknown");
    // (set_fullscreen_mode on it dereferences the missing handler and
    // panics, so it is not called)
}

#[test]
fn the_handler_names() {
    // e_fullscreen_handler's values
    assert_eq!(FULLSCREEN_HANDLER_NONE, 0);
    assert_eq!(FULLSCREEN_HANDLER_DEFAULT, 1);
    assert_eq!(FULLSCREEN_HANDLER_LAYOUT, 2);
    assert_eq!(FULLSCREEN_HANDLER_SCROLLING, 4 | 2);
    assert_ne!(FULLSCREEN_HANDLER_SCROLLING & FULLSCREEN_HANDLER_LAYOUT, 0);
    assert_eq!(FULLSCREEN_HANDLER_DEFAULT & FULLSCREEN_HANDLER_LAYOUT, 0);
    // e_fullscreen_mode and e_fullscreen_request_result
    assert_eq!(FullscreenMode::None as i8, 0);
    assert_eq!(FullscreenMode::Maximized as i8, 1);
    assert_eq!(FullscreenMode::Fullscreen as i8, 2);
    assert_eq!(FullscreenRequestResult::Failed as u8, 0);
    assert_eq!(FullscreenRequestResult::DefaultHandled as u8, 1);
    assert_eq!(FullscreenRequestResult::LayoutHandled as u8, 2);
    assert_eq!(FullscreenMutationContext::Normal as u8, 0);
    assert_eq!(FullscreenMutationContext::Transfer as u8, 1);
}

// IFullscreenHandler on its own (the default handler without an algorithm)

#[test]
fn handler_keeps_the_modes_of_its_targets() {
    let d = dwindle(&[]);
    let a = d.open("a");
    let b = d.open("b");
    let h = DefaultFullscreenHandler::new(Wp::null());
    let ta = target(&a);
    let tb = target(&b);

    assert_eq!(h.get_fullscreen_handler_name(), FULLSCREEN_HANDLER_DEFAULT);
    assert!(h.get_space().is_null());
    assert!(h.get_parent().is_null());
    assert!(!h.has_fullscreen(Some(true)));
    assert!(h.get_fullscreen(Some(true)).is_null());

    // a client mode alone: kept, but the target is not fullscreen
    h.set_target_fullscreen_mode_client(ta.clone(), FullscreenMode::Fullscreen);
    assert_eq!(
        h.get_fullscreen_modes(ta.clone()),
        modes(FullscreenMode::None, FullscreenMode::Fullscreen)
    );
    assert!(!h.is_fullscreen(ta.clone(), None, Some(true)));
    assert!(!h.has_fullscreen(Some(true)));
    assert!(h.get_fullscreen(Some(true)).is_null());

    // an internal mode: fullscreen
    h.set_target_fullscreen_mode_internal(ta.clone(), FullscreenMode::Maximized);
    assert_eq!(
        h.get_fullscreen_modes(ta.clone()),
        modes(FullscreenMode::Maximized, FullscreenMode::Fullscreen)
    );
    assert!(h.is_fullscreen(ta.clone(), None, Some(true)));
    assert!(h.is_fullscreen(ta.clone(), Some(FullscreenMode::Maximized), Some(true)));
    assert!(!h.is_fullscreen(ta.clone(), Some(FullscreenMode::Fullscreen), Some(true)));
    // FSMODE_NONE: logs, drops the negated result and compares the
    // internal mode with FSMODE_NONE
    assert!(!h.is_fullscreen(ta.clone(), Some(FullscreenMode::None), Some(true)));
    assert!(h.has_fullscreen(Some(true)));
    assert!(h.get_fullscreen(Some(true)) == ta);
    // another target is not
    assert!(!h.is_fullscreen(tb.clone(), None, Some(true)));
    assert_eq!(
        h.get_fullscreen_modes(tb.clone()),
        FullscreenModes::default()
    );

    // the internal mode off: the entry stays for its client mode
    h.set_target_fullscreen_mode_internal(ta.clone(), FullscreenMode::None);
    assert_eq!(
        h.get_fullscreen_modes(ta.clone()),
        modes(FullscreenMode::None, FullscreenMode::Fullscreen)
    );
    assert!(!h.has_fullscreen(Some(true)));

    // the client mode off too: sync_fullscreen_targets removes it
    h.set_target_fullscreen_mode_client(ta.clone(), FullscreenMode::None);
    assert_eq!(
        h.get_fullscreen_modes(ta.clone()),
        FullscreenModes::default()
    );
    assert!(h.fullscreen_handler_base().fs_targets.borrow().is_empty());

    // remove_fs_target drops an entry whatever its modes
    h.set_target_fullscreen_mode_internal(tb.clone(), FullscreenMode::Fullscreen);
    assert!(h.is_fullscreen(tb.clone(), None, Some(true)));
    h.remove_fs_target(tb.clone(), false);
    assert!(!h.is_fullscreen(tb.clone(), None, Some(true)));
    assert!(h.fullscreen_handler_base().fs_targets.borrow().is_empty());

    // a null target is nothing
    let null: Sp<dyn ITarget> = Sp::null();
    assert!(!h.is_fullscreen(null.clone(), None, Some(true)));
    assert_eq!(
        h.get_fullscreen_modes(null.clone()),
        FullscreenModes::default()
    );
    h.set_target_fullscreen_mode_internal(null.clone(), FullscreenMode::Fullscreen);
    assert!(h.fullscreen_handler_base().fs_targets.borrow().is_empty());
}

#[test]
fn handler_drops_targets_whose_window_is_gone() {
    let d = dwindle(&[]);
    let h = DefaultFullscreenHandler::new(Wp::null());
    let w = d.window("org.example.Gone", "gone");
    let t = target(&w);
    h.set_target_fullscreen_mode_internal(t.clone(), FullscreenMode::Fullscreen);
    assert!(h.has_fullscreen(Some(true)));

    // the window and its target go away: the entry expires and the next sync drops it
    drop(t);
    destroy(&w);
    drop(w);
    hyperwm_compositor::desktop::state::window_state::window_state().clear();
    h.sync_fullscreen_targets();
    assert!(!h.has_fullscreen(Some(true)));
    assert!(h.fullscreen_handler_base().fs_targets.borrow().is_empty());
}

#[test]
fn handler_request_needs_a_target_on_a_monitor() {
    let d = dwindle(&[]);
    let h = DefaultFullscreenHandler::new(Wp::null());
    let request = FullscreenRequest::default();
    assert_eq!(
        h.request_fullscreen(&request),
        FullscreenRequestResult::Failed
    );

    // a window whose workspace has no monitor
    let w = d.window("org.example.Away", "away");
    d.windows.borrow_mut().push(w.clone());
    let lonely = RegularWorkspace::create(
        WorkspaceNumberedId::new(9),
        hyperwm_compositor::desktop::desktop_types::MonitorSp::null(),
        String::new(),
        true,
    );
    w.workspace.set(lonely.clone());
    let request = FullscreenRequest {
        target: target(&w),
        current_mode: FullscreenMode::None,
        mode: FullscreenMode::Fullscreen,
    };
    assert_eq!(
        h.request_fullscreen(&request),
        FullscreenRequestResult::Failed
    );
    assert!(!h.has_fullscreen(Some(true)));
}

#[test]
fn handler_request_on_the_workspace_sets_the_mode_and_the_box() {
    let d = dwindle(&[]);
    let a = d.open("a");
    let handler = tiled_default_handler(&d);
    let handler = handler.pin();
    assert!(handler.get_space() == d.space());
    assert!(handler.get_parent() == d.algorithm());

    let request = FullscreenRequest {
        target: target(&a),
        current_mode: FullscreenMode::None,
        mode: FullscreenMode::Fullscreen,
    };
    assert_eq!(
        handler.request_fullscreen(&request),
        FullscreenRequestResult::DefaultHandled
    );
    assert!(handler.is_fullscreen(target(&a), Some(FullscreenMode::Fullscreen), Some(true)));
    assert_box(target_box(&a), MONITOR_BOX);

    assert_box(window_box(&a), MONITOR_BOX);

    // The window target's update_pos keeps a covering fullscreen window where the
    // fullscreen calls put it ("prevent re-setting a covering FS window's pos")
    a.layout_target()
        .set_position_global_box(bx(100.0, 100.0, 400.0, 300.0), 0);
    assert_box(window_box(&a), MONITOR_BOX);
    // sync_target_size_and_position compares the window's goal box, already the monitor's
    handler.sync_target_size_and_position();
    assert_box(window_box(&a), MONITOR_BOX);
    assert!(!controller().window_pos_setting_queued());
}

/// The fullscreen action on a window that is not the focused one, as the
/// part 1 acceptance tests `window_that_goes_fullscreen_becomes_active` and
/// `window_goes_fullscreen_and_receives_cursor_focus` drive it.
///
/// The action itself never moves the keyboard focus (`fullscreen_window` only
/// sets the mode). The focused window below the new fullscreen window is
/// input-blocked, which clears the focus
/// (`Window::on_input_block_state_updated`); the fullscreen window gets the
/// focus only from a later pointer or focus event. The reference behaves the
/// same way, so the focus is empty here.
#[test]
fn the_fullscreen_action_on_an_unfocused_window_clears_the_focus_below_it() {
    use hyperwm_compositor::config::shared::actions::config_actions as ca;
    use hyperwm_compositor::desktop::state::focus_state::focus_state;
    use hyperwm_compositor::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
    use hyperwm_compositor::desktop::view::focusable::focusable::IFocusable;

    let d = dwindle(&[]);
    let a = d.open("a");
    let b = d.open("b");
    assert!(focus_state().window() == b);

    ca::fullscreen_window(FullscreenMode::Fullscreen, false, Some(a.clone()))
        .expect("the action succeeds");

    assert!(controller().is_fullscreen(&a));
    assert!(!controller().is_fullscreen(&b));
    // the covered window is blocked and loses the focus; the action does not hand it over
    assert!(b.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN));
    assert!(!focus_state().window().valid());
    assert!(!focus_state().is_window_active(&a));

    // the fullscreen window takes the focus when it is focused explicitly
    d.focus(&a);
    assert!(focus_state().window() == a);
    assert!(focus_state().is_window_active(&a));
}
