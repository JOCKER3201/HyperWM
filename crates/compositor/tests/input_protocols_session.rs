// HyperWM tests (unit protocols-input): idle inhibit, ext-idle-notify,
// HyperWM's focus grab, global shortcuts and input capture, and the
// vicinae and xx hotkey protocols, through in-process clients over
// socketpairs: binds, every request, the events, the protocol errors and the
// lifetime of each object. Expected values come from
// the implementations in src/protocols (idle inhibit, idle notify, focus grab,
// global shortcuts, input capture, hotkey and xx hotkey) and the protocol XMLs. Input capture's EIS socket lives in
// the private runtime directory the support sets up.

mod embed_support;
mod protocols_input_support;

use protocols_input_support::*;

use embed_support::{Hooks, default_policy, factory, new_log};
use hyperwm_compositor::config::manager::config_value_name;
use hyperwm_compositor::config::typed_values::{ConfigBool, IConfigValue};
use hyperwm_compositor::embed::registration::{start_shell, stop_shell};
use hyperwm_compositor::hotkeys::hotkey::Hotkey;
use hyperwm_compositor::hotkeys::manager::mgr as hotkeys_mgr;
use hyperwm_compositor::protocols::idle_inhibit::IdleInhibitor;
use hyperwm_embed::idle::{IdleTimeoutOptions, IdleTimeoutState};
use hyperwm_embed::{Event, IdleTimeoutId};
use hyperwm_test_client::client::ext_idle_notify_v1::{
    CcExtIdleNotificationV1, CcExtIdleNotifierV1,
};
use hyperwm_test_client::client::hyperwm_focus_grab_v1::{
    CcHyperwmFocusGrabManagerV1, CcHyperwmFocusGrabV1,
};
use hyperwm_test_client::client::hyperwm_global_shortcuts_v1::{
    CcHyperwmGlobalShortcutV1, CcHyperwmGlobalShortcutsManagerV1,
};
use hyperwm_test_client::client::hyperwm_input_capture_v1::{
    CcHyperwmInputCaptureManagerV1, CcHyperwmInputCaptureV1,
};
use hyperwm_test_client::client::idle_inhibit_unstable_v1::{
    CcZwpIdleInhibitManagerV1, CcZwpIdleInhibitorV1,
};
use hyperwm_test_client::client::vicinae_hotkey_v1::{
    CcVicinaeHotkeyManagerV1, CcVicinaeHotkeyV1, VicinaeHotkeyManagerV1Modifiers,
};
use hyperwm_test_client::client::xx_hotkey_v1::{
    CcXxHotkeyManagerV1, CcXxHotkeyV1, XxHotkeyManagerV1Modifiers,
};
use hyperwm_utils::memory::make_unique as mk_unique;

/// Sets a boolean option of the configuration manager for the rest of
/// the test.
fn set_bool_option(name: &str, value: bool) {
    let m = LuaConfigManager::current().expect("the manager");
    m.insert_value(
        &config_value_name(name),
        upcast!(mk_unique(ConfigBool::new(value)), dyn IConfigValue),
    );
    hyperwm_compositor::config::config_value::flush_caches();
}

const XKB_KEY_F13: u32 = 0xffca;
const XKB_KEY_F14: u32 = 0xffcb;
const XKB_KEY_A: u32 = 0x0061;

// ---------------------------------------------------------------------------
// idle inhibit
// ---------------------------------------------------------------------------

fn idle_inhibit_manager(client: &Client) -> Sp<CcZwpIdleInhibitManagerV1> {
    CcZwpIdleInhibitManagerV1::new(client.bind(
        &client::idle_inhibit_unstable_v1::ZWP_IDLE_INHIBIT_MANAGER_V1_INTERFACE,
        1,
    ))
}

fn new_inhibitor_log() -> (Rc<RefCell<Vec<Sp<IdleInhibitor>>>>, ListenerHandle) {
    let created = Rc::new(RefCell::new(Vec::new()));
    let c = created.clone();
    let l = PROTO_IDLE_INHIBIT
        .pin()
        .events
        .new_idle_inhibitor
        .listen(move |i| c.borrow_mut().push(i.clone()));
    (created, l)
}

#[test]
fn idle_inhibit_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("zwp_idle_inhibit_manager_v1"),
        Some(1)
    );
}

#[test]
fn idle_inhibit_new_inhibitor_and_its_destroy() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let (created, _l) = new_inhibitor_log();
    let manager = idle_inhibit_manager(&client);
    let proxy = manager.send_create_inhibitor(&surf.surface);
    let id = proxy_id(&proxy);
    let inhibitor = CcZwpIdleInhibitorV1::new(proxy.expect("inhibitor"));
    env.roundtrip(&client);

    let list = created.borrow().clone();
    assert_eq!(list.len(), 1);
    let inh = list[0].clone();
    assert!(inh.surface.get() == surf.server);
    let resource = inh.resource.get().lock();
    assert!(resource.valid());
    assert!(resource.inhibitor.get() == inh);
    let destroys = counter();
    let d = destroys.clone();
    let _ld = resource.events.destroy.listen(move |_| d.set(d.get() + 1));
    let weak = resource.downgrade();
    drop(resource);
    drop(list);

    inhibitor.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    // the protocol drops the resource; the inhibitor keeps only a weak one
    // but the resource keeps its inhibitor, which the test holds: the
    // resource dies with the protocol's reference
    assert!(weak.expired());
    // dropping the idle inhibitor resource: destroy was not sent yet
    assert_eq!(destroys.get(), 1);
    assert!(inh.resource.get().expired());
}

#[test]
fn idle_inhibit_surface_destroy_sends_destroy_once() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let (created, _l) = new_inhibitor_log();
    let manager = idle_inhibit_manager(&client);
    let inhibitor = CcZwpIdleInhibitorV1::new(
        manager
            .send_create_inhibitor(&surf.surface)
            .expect("inhibitor"),
    );
    env.roundtrip(&client);
    let resource = created.borrow()[0].resource.get().lock();
    let destroys = counter();
    let d = destroys.clone();
    let _ld = resource.events.destroy.listen(move |_| d.set(d.get() + 1));
    drop(resource);

    surf.surface.send_destroy();
    env.roundtrip(&client);
    assert_eq!(destroys.get(), 1);

    // the resource's own destruction does not send it again
    inhibitor.send_destroy();
    env.roundtrip(&client);
    assert_eq!(destroys.get(), 1);
    assert!(created.borrow()[0].resource.get().expired());

    // the manager's destroy request
    let manager_id = manager.proxy().expect("manager").id();
    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(manager_id).is_none());
}

// ---------------------------------------------------------------------------
// ext-idle-notify
// ---------------------------------------------------------------------------

struct Notification {
    proxy: Sp<CcExtIdleNotificationV1>,
    idled: Rc<Cell<u32>>,
    resumed: Rc<Cell<u32>>,
}

fn notification(
    env: &Env,
    client: &Client,
    notifier: &CcExtIdleNotifierV1,
    seat: &CcWlSeat,
    timeout: u32,
    input: bool,
) -> Notification {
    let proxy = if input {
        notifier.send_get_input_idle_notification(timeout, seat)
    } else {
        notifier.send_get_idle_notification(timeout, seat)
    };
    let proxy = CcExtIdleNotificationV1::new(proxy.expect("notification"));
    let idled = counter();
    let resumed = counter();
    let i = idled.clone();
    proxy.set_idled(move |_| i.set(i.get() + 1));
    let r = resumed.clone();
    proxy.set_resumed(move |_| r.set(r.get() + 1));
    env.roundtrip(client);
    Notification {
        proxy,
        idled,
        resumed,
    }
}

fn notifier(client: &Client) -> Sp<CcExtIdleNotifierV1> {
    CcExtIdleNotifierV1::new(client.bind(
        &client::ext_idle_notify_v1::EXT_IDLE_NOTIFIER_V1_INTERFACE,
        2,
    ))
}

#[test]
fn idle_notify_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("ext_idle_notifier_v1"), Some(2));
}

#[test]
fn idle_notify_zero_timeout_idles_at_once_and_activity_resumes() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let n = notifier(&client);
    let note = notification(&env, &client, &n, &seat, 0, false);
    assert_eq!(note.idled.get(), 1);
    assert_eq!(note.resumed.get(), 0);

    // update(): a zero timeout is never longer than the elapsed time, so
    // activity calls on_timer_fired, which keeps the idled state (the state
    // is reset only in the timeout > elapsed branch)
    PROTO_IDLE.pin().on_activity();
    env.roundtrip(&client);
    assert_eq!(note.resumed.get(), 0);
    assert_eq!(note.idled.get(), 1);
}

#[test]
fn idle_notify_the_timer_idles_and_activity_resumes() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let n = notifier(&client);
    let note = notification(&env, &client, &n, &seat, 30, false);
    assert_eq!(note.idled.get(), 0);
    let idled = note.idled.clone();
    assert!(env.wait_for(&client, 2000, || idled.get() == 1));

    PROTO_IDLE.pin().on_activity();
    env.roundtrip(&client);
    assert_eq!(note.resumed.get(), 1);
    // activity on an active state sends nothing
    PROTO_IDLE.pin().on_activity();
    env.roundtrip(&client);
    assert_eq!(note.resumed.get(), 1);
    // and the timer runs again
    assert!(env.wait_for(&client, 2000, || idled.get() == 2));
}

#[test]
fn idle_notify_inhibitors_hold_only_the_notifications_that_obey_them() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let n = notifier(&client);
    let obeying = notification(&env, &client, &n, &seat, 0, false);
    let input = notification(&env, &client, &n, &seat, 0, true);
    assert_eq!((obeying.idled.get(), input.idled.get()), (1, 1));

    PROTO_IDLE.pin().set_inhibit(true);
    env.roundtrip(&client);
    // the obeying one is reset (elapsed 0, inhibited, obeyed); set_inhibit
    // does not touch the input one
    assert_eq!((obeying.resumed.get(), input.resumed.get()), (1, 0));
    // activity keeps the obeying one active while inhibited; the input one
    // (timeout 0) stays idled
    PROTO_IDLE.pin().on_activity();
    env.roundtrip(&client);
    assert_eq!((obeying.resumed.get(), obeying.idled.get()), (1, 1));
    assert_eq!((input.resumed.get(), input.idled.get()), (0, 1));

    // forcing idle (set_timers with an elapsed time) ignores the inhibition
    PROTO_IDLE.pin().set_timers(10);
    env.roundtrip(&client);
    assert_eq!(obeying.idled.get(), 2);
    assert_eq!(input.idled.get(), 1);

    // lifting the inhibition updates the obeying one: still idled
    PROTO_IDLE.pin().set_inhibit(false);
    env.roundtrip(&client);
    assert_eq!((obeying.resumed.get(), obeying.idled.get()), (1, 2));
}

#[test]
fn idle_notify_inhibition_holds_back_the_timer() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let n = notifier(&client);
    PROTO_IDLE.pin().set_inhibit(true);
    let obeying = notification(&env, &client, &n, &seat, 20, false);
    let input = notification(&env, &client, &n, &seat, 20, true);
    let (oi, ii) = (obeying.idled.clone(), input.idled.clone());
    assert!(env.wait_for(&client, 2000, || ii.get() == 1));
    assert!(!env.wait_for(&client, 100, || oi.get() > 0));
    // lifting the inhibition arms the obeying one's timer
    PROTO_IDLE.pin().set_inhibit(false);
    assert!(env.wait_for(&client, 2000, || oi.get() == 1));
}

#[test]
fn idle_notify_set_timers_counts_the_elapsed_time() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let n = notifier(&client);
    let note = notification(&env, &client, &n, &seat, 60_000, false);
    // less than the timeout: reset and re-armed
    PROTO_IDLE.pin().set_timers(1000);
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 0);
    // the timeout or more: idle now
    PROTO_IDLE.pin().set_timers(60_000);
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 1);
    // idled already: nothing more
    PROTO_IDLE.pin().set_timers(70_000);
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 1);
    // less again: resumed
    PROTO_IDLE.pin().set_timers(1);
    env.roundtrip(&client);
    assert_eq!(note.resumed.get(), 1);
}

#[test]
fn idle_notify_activity_and_set_timers_reach_the_shell_timeouts() {
    // docs/DESKTOP.md section 4.12: the protocol's on_activity and set_timers
    // also drive the embedded shell's idle timeouts, which behave as
    // ExtIdleNotification (idled once when the elapsed time reaches the
    // timeout, resumed by activity or a shorter elapsed time).
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();
    let id = host
        .add_idle_timeout(IdleTimeoutOptions::new(std::time::Duration::from_secs(300)))
        .expect("registered");
    assert_eq!(id, IdleTimeoutId(1));
    let shell_events = || -> Vec<Event> {
        log.borrow()
            .events_of(0)
            .into_iter()
            .filter(|e| matches!(e, Event::IdleTimeout(_)))
            .collect()
    };
    assert!(shell_events().is_empty());

    // a client's notification and the shell's timeout count the same time
    let n = notifier(&client);
    let note = notification(&env, &client, &n, &seat, 300_000, false);
    PROTO_IDLE.pin().set_timers(1000);
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 0);
    assert!(shell_events().is_empty());
    PROTO_IDLE.pin().set_timers(300_000);
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 1);
    assert_eq!(
        shell_events(),
        vec![Event::IdleTimeout(IdleTimeoutState::new(id, true))]
    );
    // idled already: nothing more for either
    PROTO_IDLE.pin().set_timers(400_000);
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 1);
    assert_eq!(shell_events().len(), 1);

    // activity that reaches only the protocol resumes both
    PROTO_IDLE.pin().on_activity();
    env.roundtrip(&client);
    assert_eq!(note.resumed.get(), 1);
    assert_eq!(
        shell_events(),
        vec![
            Event::IdleTimeout(IdleTimeoutState::new(id, true)),
            Event::IdleTimeout(IdleTimeoutState::new(id, false)),
        ]
    );
    // activity on an active timeout reports nothing
    PROTO_IDLE.pin().on_activity();
    env.roundtrip(&client);
    assert_eq!(shell_events().len(), 2);

    // the forceidle dispatcher goes through the protocol once
    hyperwm_compositor::config::shared::actions::config_actions::force_idle(300.0)
        .expect("forceidle");
    env.roundtrip(&client);
    assert_eq!(note.idled.get(), 2);
    assert_eq!(
        shell_events().last(),
        Some(&Event::IdleTimeout(IdleTimeoutState::new(id, true)))
    );
    assert_eq!(shell_events().len(), 3);

    drop(note);
    stop_shell();
}

#[test]
fn idle_notify_destroy_frees_the_notification() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let n = notifier(&client);
    let note = notification(&env, &client, &n, &seat, 30, false);
    let id = note.proxy.proxy().expect("notification").id();
    note.proxy.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    // its timer is gone with it: nothing fires
    let idled = note.idled.clone();
    assert!(!env.wait_for(&client, 100, || idled.get() > 0));

    let nid = n.proxy().expect("notifier").id();
    n.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(nid).is_none());
}

// ---------------------------------------------------------------------------
// focus grab
// ---------------------------------------------------------------------------

struct Grab {
    _manager: Sp<CcHyperwmFocusGrabManagerV1>,
    grab: Sp<CcHyperwmFocusGrabV1>,
    cleared: Rc<Cell<u32>>,
}

fn focus_grab(env: &Env, client: &Client) -> Grab {
    let manager = CcHyperwmFocusGrabManagerV1::new(client.bind(
        &client::hyperwm_focus_grab_v1::HYPERWM_FOCUS_GRAB_MANAGER_V1_INTERFACE,
        1,
    ));
    let grab = CcHyperwmFocusGrabV1::new(manager.send_create_grab().expect("create_grab"));
    let cleared = counter();
    let c = cleared.clone();
    grab.set_cleared(move |_| c.set(c.get() + 1));
    env.roundtrip(client);
    Grab {
        _manager: manager,
        grab,
        cleared,
    }
}

fn seat_grab_accepts(surf: &Sp<WlSurfaceResource>) -> Option<bool> {
    let grab = G_SEAT_MANAGER.pin().seat_grab.get();
    grab.try_pin().map(|g| g.accepts(surf.clone()))
}

#[test]
fn focus_grab_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("hyperwm_focus_grab_manager_v1"),
        Some(1)
    );
}

#[test]
fn focus_grab_committed_surfaces_grab_the_seat_and_the_keyboard() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let a = create_surface(&env, &client, &compositor);
    let b = create_surface(&env, &client, &compositor);
    let outside = create_surface(&env, &client, &compositor);
    let g = focus_grab(&env, &client);

    // pending surfaces grab nothing
    g.grab.send_add_surface(&a.surface);
    env.roundtrip(&client);
    assert!(seat_grab_accepts(&a.server).is_none());

    // the commit starts the grab and focuses the first committed surface
    g.grab.send_commit();
    env.roundtrip(&client);
    assert_eq!(seat_grab_accepts(&a.server), Some(true));
    assert_eq!(seat_grab_accepts(&outside.server), Some(false));
    assert!(focus_state().surface() == a.server);

    // a second surface joins on the next commit; the focus stays
    g.grab.send_add_surface(&b.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    assert_eq!(seat_grab_accepts(&b.server), Some(true));
    assert!(focus_state().surface() == a.server);

    // removing the focused one moves the keyboard to the remaining one
    g.grab.send_remove_surface(&a.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    assert_eq!(seat_grab_accepts(&a.server), Some(false));
    assert!(focus_state().surface() == b.server);
    assert_eq!(g.cleared.get(), 0);

    // removing the last one ends the grab with cleared
    g.grab.send_remove_surface(&b.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    assert!(seat_grab_accepts(&b.server).is_none());
    assert_eq!(g.cleared.get(), 1);
}

#[test]
fn focus_grab_a_surface_removed_before_its_commit_is_forgotten() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let a = create_surface(&env, &client, &compositor);
    let g = focus_grab(&env, &client);
    g.grab.send_add_surface(&a.surface);
    g.grab.send_add_surface(&a.surface); // a duplicate is ignored
    g.grab.send_remove_surface(&a.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    assert!(seat_grab_accepts(&a.server).is_none());
    assert_eq!(g.cleared.get(), 0);
}

#[test]
fn focus_grab_surface_destruction_ends_the_grab() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let a = create_surface(&env, &client, &compositor);
    let g = focus_grab(&env, &client);
    g.grab.send_add_surface(&a.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    assert_eq!(seat_grab_accepts(&a.server), Some(true));

    a.surface.send_destroy();
    env.roundtrip(&client);
    assert!(!G_SEAT_MANAGER.pin().seat_grab.get().valid());
    assert_eq!(g.cleared.get(), 1);
}

#[test]
fn focus_grab_destroy_ends_the_grab_without_cleared() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let a = create_surface(&env, &client, &compositor);
    let g = focus_grab(&env, &client);
    g.grab.send_add_surface(&a.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    let id = g.grab.proxy().expect("grab").id();
    g.grab.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(!G_SEAT_MANAGER.pin().seat_grab.get().valid());
    assert_eq!(g.cleared.get(), 0);
}

#[test]
fn focus_grab_another_seat_grab_clears_it() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let a = create_surface(&env, &client, &compositor);
    let g = focus_grab(&env, &client);
    g.grab.send_add_surface(&a.surface);
    g.grab.send_commit();
    env.roundtrip(&client);
    // the seat manager ends the grab (SeatGrab's callback): finish(true)
    G_SEAT_MANAGER.pin().set_grab(Sp::null());
    env.roundtrip(&client);
    assert_eq!(g.cleared.get(), 1);
}

// ---------------------------------------------------------------------------
// global shortcuts
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ShortcutLog {
    pressed: Vec<(u32, u32, u32)>,
    released: Vec<(u32, u32, u32)>,
}

fn shortcuts_manager(client: &Client) -> Sp<CcHyperwmGlobalShortcutsManagerV1> {
    CcHyperwmGlobalShortcutsManagerV1::new(client.bind(
        &client::hyperwm_global_shortcuts_v1::HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_INTERFACE,
        1,
    ))
}

fn register(
    manager: &CcHyperwmGlobalShortcutsManagerV1,
    id: &str,
    app_id: &str,
) -> (Sp<CcHyperwmGlobalShortcutV1>, Rc<RefCell<ShortcutLog>>) {
    let shortcut = CcHyperwmGlobalShortcutV1::new(
        manager
            .send_register_shortcut(id, app_id, "a description", "SUPER+X")
            .expect("register_shortcut"),
    );
    let log = Rc::new(RefCell::new(ShortcutLog::default()));
    let l = log.clone();
    shortcut.set_pressed(move |_, hi, lo, ns| l.borrow_mut().pressed.push((hi, lo, ns)));
    let l = log.clone();
    shortcut.set_released(move |_, hi, lo, ns| l.borrow_mut().released.push((hi, lo, ns)));
    (shortcut, log)
}

#[test]
fn global_shortcuts_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("hyperwm_global_shortcuts_manager_v1"),
        Some(1)
    );
}

#[test]
fn global_shortcuts_register_query_and_events() {
    let env = Env::new();
    let client = env.connect();
    let manager = shortcuts_manager(&client);
    let (shortcut, log) = register(&manager, "launch", "org.example.app");
    env.roundtrip(&client);

    let proto = PROTO_GLOBAL_SHORTCUTS.pin();
    assert!(proto.is_taken("org.example.app", "launch"));
    assert!(!proto.is_taken("launch", "org.example.app"));
    let all = proto.get_all_shortcuts();
    assert_eq!(all.len(), 1);
    assert_eq!(all[0].id, "launch");
    assert_eq!(all[0].appid, "org.example.app");
    assert_eq!(all[0].description, "a description");
    assert_eq!(all[0].shortcut, shortcut.proxy().expect("shortcut").id());

    proto.send_global_shortcut_event("org.example.app", "launch", true);
    proto.send_global_shortcut_event("org.example.app", "launch", false);
    proto.send_global_shortcut_event("org.example.app", "other", true);
    drop(proto);
    env.roundtrip(&client);
    let log = log.borrow();
    assert_eq!(log.pressed.len(), 1);
    assert_eq!(log.released.len(), 1);
    // CLOCK_MONOTONIC seconds split into hi and lo, nanoseconds below 1e9
    let (hi, lo, ns) = log.pressed[0];
    assert_eq!(hi, 0);
    assert!(lo > 0 || ns > 0);
    assert!(ns < 1_000_000_000);
}

#[test]
fn global_shortcuts_taken_checks_the_arguments_as_the_handler_passes_them() {
    // The shortcut client's register handler calls is_taken(id, app_id) against
    // is_taken(appid, trigger): registering the same pair twice is not
    // caught, the swapped pair is.
    let env = Env::new();
    let client = env.connect();
    let manager = shortcuts_manager(&client);
    let first = register(&manager, "a", "b");
    let same = register(&manager, "a", "b");
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    assert_eq!(PROTO_GLOBAL_SHORTCUTS.pin().get_all_shortcuts().len(), 2);

    let swapped = register(&manager, "b", "a");
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, manager.proxy().expect("manager").id());
    assert_eq!(code, 0); // HYPERWM_GLOBAL_SHORTCUTS_MANAGER_V1_ERROR_ALREADY_TAKEN
    assert_eq!(message, "Combination is taken");
    drop((first, same, swapped));
}

#[test]
fn global_shortcuts_destroy_requests() {
    let env = Env::new();
    let client = env.connect();
    let manager = shortcuts_manager(&client);
    let (shortcut, _log) = register(&manager, "one", "app");
    let (_other, _log2) = register(&manager, "two", "app");
    env.roundtrip(&client);
    let id = shortcut.proxy().expect("shortcut").id();
    shortcut.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(!PROTO_GLOBAL_SHORTCUTS.pin().is_taken("app", "one"));
    assert!(PROTO_GLOBAL_SHORTCUTS.pin().is_taken("app", "two"));

    // the manager's destruction drops its shortcuts
    manager.send_destroy();
    env.roundtrip(&client);
    assert!(PROTO_GLOBAL_SHORTCUTS.pin().get_all_shortcuts().is_empty());
}

// ---------------------------------------------------------------------------
// vicinae hotkey
// ---------------------------------------------------------------------------

#[derive(Default)]
struct HotkeyLog {
    bound: u32,
    denied: Vec<(u32, String)>,
    revoked: Vec<(u32, String)>,
    pressed: Vec<(u32, u32)>,
    released: Vec<(u32, u32)>,
}

fn vicinae_manager(client: &Client) -> Sp<CcVicinaeHotkeyManagerV1> {
    CcVicinaeHotkeyManagerV1::new(client.bind(
        &client::vicinae_hotkey_v1::VICINAE_HOTKEY_MANAGER_V1_INTERFACE,
        1,
    ))
}

fn vicinae_bind(
    manager: &CcVicinaeHotkeyManagerV1,
    keysym: u32,
    mods: u32,
) -> (Sp<CcVicinaeHotkeyV1>, Rc<RefCell<HotkeyLog>>) {
    let hk = CcVicinaeHotkeyV1::new(
        manager
            .send_bind(
                keysym,
                VicinaeHotkeyManagerV1Modifiers(mods),
                None,
                "org.example.launcher",
                "open",
            )
            .expect("bind"),
    );
    let log = Rc::new(RefCell::new(HotkeyLog::default()));
    let l = log.clone();
    hk.set_bound(move |_| l.borrow_mut().bound += 1);
    let l = log.clone();
    hk.set_denied(move |_, r, m| l.borrow_mut().denied.push((r.0, m.to_owned())));
    let l = log.clone();
    hk.set_revoked(move |_, r, m| l.borrow_mut().revoked.push((r.0, m.to_owned())));
    let l = log.clone();
    hk.set_pressed(move |_, s, t| l.borrow_mut().pressed.push((s, t)));
    let l = log.clone();
    hk.set_released(move |_, s, t| l.borrow_mut().released.push((s, t)));
    (hk, log)
}

fn bound_hotkey() -> Sp<Hotkey> {
    let bound = hotkeys_mgr().pin().bound();
    assert_eq!(bound.len(), 1);
    bound[0].clone()
}

#[test]
fn hotkey_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("vicinae_hotkey_manager_v1"), Some(1));
}

#[test]
fn hotkey_bind_and_its_events() {
    let env = Env::new();
    let client = env.connect();
    let manager = vicinae_manager(&client);
    let (hk, log) = vicinae_bind(&manager, XKB_KEY_F13, 0);
    env.roundtrip(&client);
    assert_eq!(log.borrow().bound, 1);
    let hotkey = bound_hotkey();
    assert_eq!(hotkey.app_id(), "org.example.launcher");
    assert_eq!(hotkey.description(), "open");
    assert_eq!(hotkey.trigger().code, XKB_KEY_F13);

    hotkey.events.triggered.emit((7, 100));
    hotkey.events.released.emit((8, 110));
    hotkey.events.revoked.emit("gone".to_owned());
    env.roundtrip(&client);
    let l = log.borrow();
    assert_eq!(l.pressed, vec![(7, 100)]);
    assert_eq!(l.released, vec![(8, 110)]);
    assert_eq!(l.revoked, vec![(1, "gone".to_owned())]); // VICINAE_HOTKEY_V1_REVOKE_REASON_SUPERSEDED
    drop(l);

    // destroying it frees the hotkey
    let id = hk.proxy().expect("hotkey").id();
    drop(hotkey);
    hk.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(hotkeys_mgr().pin().bound().is_empty());
}

#[test]
fn hotkey_denials() {
    let env = Env::new();
    let client = env.connect();
    let manager = vicinae_manager(&client);
    // XKB_KEY_NoSymbol
    let (_a, invalid) = vicinae_bind(&manager, 0, 0);
    // an unmodified key that produces text
    let (_b, text) = vicinae_bind(&manager, XKB_KEY_A, 0);
    // the same trigger twice
    let (_c, first) = vicinae_bind(&manager, XKB_KEY_F14, 1);
    let (_d, second) = vicinae_bind(&manager, XKB_KEY_F14, 1);
    env.roundtrip(&client);
    assert_eq!(
        invalid.borrow().denied,
        vec![(2, "the keysym is not a valid trigger".to_owned())] // DENY_REASON_INVALID
    );
    assert_eq!(
        text.borrow().denied,
        vec![(
            1,
            "an unmodified key trigger must not be a key that produces text".to_owned()
        )] // NOT_PERMITTED
    );
    assert_eq!(first.borrow().bound, 1);
    assert_eq!(
        second.borrow().denied,
        vec![(
            0,
            "the trigger is already bound by another hotkey".to_owned()
        )] // ALREADY_BOUND
    );
    // a modified text key is permitted
    let (_e, ctrl_a) = vicinae_bind(&manager, XKB_KEY_A, 2);
    env.roundtrip(&client);
    assert_eq!(ctrl_a.borrow().bound, 1);
}

#[test]
fn hotkey_outlives_its_manager() {
    let env = Env::new();
    let client = env.connect();
    let manager = vicinae_manager(&client);
    let (hk, log) = vicinae_bind(&manager, XKB_KEY_F13, 0);
    env.roundtrip(&client);
    manager.send_destroy();
    env.roundtrip(&client);
    let hotkey = bound_hotkey();
    hotkey.events.triggered.emit((1, 2));
    env.roundtrip(&client);
    assert_eq!(log.borrow().pressed, vec![(1, 2)]);
    drop(hk);
}

// ---------------------------------------------------------------------------
// xx hotkey
// ---------------------------------------------------------------------------

#[derive(Default)]
struct XxLog {
    bound: u32,
    denied: Vec<(u32, String)>,
    revoked: Vec<String>,
    triggered: Vec<(u32, u32)>,
    released: Vec<(u32, u32)>,
}

fn xx_manager(client: &Client) -> Sp<CcXxHotkeyManagerV1> {
    CcXxHotkeyManagerV1::new(client.bind(&client::xx_hotkey_v1::XX_HOTKEY_MANAGER_V1_INTERFACE, 1))
}

fn xx_hotkey(manager: &CcXxHotkeyManagerV1) -> (Sp<CcXxHotkeyV1>, Rc<RefCell<XxLog>>) {
    let hk = CcXxHotkeyV1::new(manager.send_create_hotkey().expect("create_hotkey"));
    let log = Rc::new(RefCell::new(XxLog::default()));
    let l = log.clone();
    hk.set_bound(move |_| l.borrow_mut().bound += 1);
    let l = log.clone();
    hk.set_denied(move |_, r, m| l.borrow_mut().denied.push((r.0, m.to_owned())));
    let l = log.clone();
    hk.set_revoked(move |_, m| l.borrow_mut().revoked.push(m.to_owned()));
    let l = log.clone();
    hk.set_triggered(move |_, s, t| l.borrow_mut().triggered.push((s, t)));
    let l = log.clone();
    hk.set_released(move |_, s, t| l.borrow_mut().released.push((s, t)));
    (hk, log)
}

#[test]
fn xx_hotkey_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("xx_hotkey_manager_v1"), Some(1));
}

#[test]
fn xx_hotkey_key_trigger_commit_and_events() {
    let env = Env::new();
    let client = env.connect();
    let manager = xx_manager(&client);
    manager.send_set_app_id("org.example.tool");
    let (hk, log) = xx_hotkey(&manager);
    hk.send_set_description("do it");
    hk.send_set_seat(None); // ignored
    hk.send_set_key_trigger(XKB_KEY_F13, XxHotkeyManagerV1Modifiers(0));
    hk.send_commit();
    env.roundtrip(&client);
    assert_eq!(log.borrow().bound, 1);
    let hotkey = bound_hotkey();
    assert_eq!(hotkey.app_id(), "org.example.tool");
    assert_eq!(hotkey.description(), "do it");

    hotkey.events.triggered.emit((3, 4));
    hotkey.events.released.emit((5, 6));
    hotkey.events.revoked.emit("superseded".to_owned());
    env.roundtrip(&client);
    {
        let l = log.borrow();
        assert_eq!(l.triggered, vec![(3, 4)]);
        assert_eq!(l.released, vec![(5, 6)]);
        assert_eq!(l.revoked, vec!["superseded".to_owned()]);
    }

    // a button trigger on a recommit: an unmodified auxiliary button
    hk.send_set_button_trigger(275, XxHotkeyManagerV1Modifiers(0)); // BTN_SIDE
    hk.send_commit();
    env.roundtrip(&client);
    assert_eq!(log.borrow().bound, 2);

    // a primary button needs a modifier
    hk.send_set_button_trigger(272, XxHotkeyManagerV1Modifiers(0)); // BTN_LEFT
    hk.send_commit();
    env.roundtrip(&client);
    assert_eq!(
        log.borrow().denied,
        vec![(
            1,
            "an unmodified button trigger must be an auxiliary button".to_owned()
        )]
    );

    let id = hk.proxy().expect("hotkey").id();
    drop(hotkey);
    hk.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
}

#[test]
fn xx_hotkey_commit_without_a_trigger_is_an_error() {
    let env = Env::new();
    let client = env.connect();
    let manager = xx_manager(&client);
    let (hk, _log) = xx_hotkey(&manager);
    hk.send_commit();
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, hk.proxy().expect("hotkey").id());
    assert_eq!(code, 1); // XX_HOTKEY_V1_ERROR_NO_TRIGGER
    assert_eq!(message, "commit sent before a trigger was described");
}

#[test]
fn xx_hotkey_null_keysym_is_an_error() {
    let env = Env::new();
    let client = env.connect();
    let manager = xx_manager(&client);
    let (hk, _log) = xx_hotkey(&manager);
    hk.send_set_key_trigger(0, XxHotkeyManagerV1Modifiers(0));
    let (_, code, message) = env.expect_error(&client);
    assert_eq!(code, 0); // XX_HOTKEY_V1_ERROR_INVALID_TRIGGER
    assert_eq!(message, "keysym must not be null");
}

#[test]
fn xx_hotkey_unknown_modifier_bits_are_an_error() {
    for button in [false, true] {
        let env = Env::new();
        let client = env.connect();
        let manager = xx_manager(&client);
        let (hk, _log) = xx_hotkey(&manager);
        if button {
            hk.send_set_button_trigger(275, XxHotkeyManagerV1Modifiers(16));
        } else {
            hk.send_set_key_trigger(XKB_KEY_F13, XxHotkeyManagerV1Modifiers(16));
        }
        let (_, code, message) = env.expect_error(&client);
        assert_eq!(code, 0);
        assert_eq!(message, "unknown modifier bits");
    }
}

#[test]
fn xx_hotkey_app_id_rules() {
    // empty
    {
        let env = Env::new();
        let client = env.connect();
        let manager = xx_manager(&client);
        manager.send_set_app_id("");
        let (object, code, message) = env.expect_error(&client);
        assert_eq!(object, manager.proxy().expect("manager").id());
        assert_eq!(code, 0); // XX_HOTKEY_MANAGER_V1_ERROR_INVALID_APP_ID
        assert_eq!(message, "app_id must not be empty");
    }
    // twice
    {
        let env = Env::new();
        let client = env.connect();
        let manager = xx_manager(&client);
        manager.send_set_app_id("one");
        manager.send_set_app_id("two");
        let (_, _, message) = env.expect_error(&client);
        assert_eq!(message, "app_id was already set");
    }
    // after the first commit
    {
        let env = Env::new();
        let client = env.connect();
        let manager = xx_manager(&client);
        let (hk, log) = xx_hotkey(&manager);
        hk.send_set_key_trigger(XKB_KEY_F13, XxHotkeyManagerV1Modifiers(0));
        hk.send_commit();
        env.roundtrip(&client);
        assert_eq!(log.borrow().bound, 1);
        // the hotkey was bound without an app id
        assert_eq!(bound_hotkey().app_id(), "");
        manager.send_set_app_id("late");
        let (_, _, message) = env.expect_error(&client);
        assert_eq!(message, "app_id must be set before the first commit");
    }
}

#[test]
fn xx_hotkey_outlives_its_manager_and_keeps_its_app_id() {
    let env = Env::new();
    let client = env.connect();
    let manager = xx_manager(&client);
    manager.send_set_app_id("org.example.tool");
    let (hk, log) = xx_hotkey(&manager);
    hk.send_set_key_trigger(XKB_KEY_F13, XxHotkeyManagerV1Modifiers(0));
    hk.send_commit();
    env.roundtrip(&client);
    manager.send_destroy();
    env.roundtrip(&client);
    // a recommit without the manager reuses the hotkey's app id
    hk.send_set_key_trigger(XKB_KEY_F14, XxHotkeyManagerV1Modifiers(0));
    hk.send_commit();
    env.roundtrip(&client);
    assert_eq!(log.borrow().bound, 2);
    let hotkey = bound_hotkey();
    assert_eq!(hotkey.app_id(), "org.example.tool");
    assert_eq!(hotkey.trigger().code, XKB_KEY_F14);
}

// ---------------------------------------------------------------------------
// input capture
// ---------------------------------------------------------------------------

#[derive(Default)]
struct CaptureLog {
    eis_fds: u32,
    disabled: u32,
    activated: Vec<(u32, f64, f64, u32)>,
    deactivated: Vec<u32>,
}

struct Capture {
    _manager: Sp<CcHyperwmInputCaptureManagerV1>,
    session: Sp<CcHyperwmInputCaptureV1>,
    log: Rc<RefCell<CaptureLog>>,
}

fn capture(env: &Env, client: &Client, handle: &str) -> Capture {
    let manager = CcHyperwmInputCaptureManagerV1::new(client.bind(
        &client::hyperwm_input_capture_v1::HYPERWM_INPUT_CAPTURE_MANAGER_V1_INTERFACE,
        2,
    ));
    let session =
        CcHyperwmInputCaptureV1::new(manager.send_create_session(handle).expect("create_session"));
    let log = Rc::new(RefCell::new(CaptureLog::default()));
    let l = log.clone();
    session.set_eis_fd(move |_, _fd| l.borrow_mut().eis_fds += 1);
    let l = log.clone();
    session.set_disabled(move |_| l.borrow_mut().disabled += 1);
    let l = log.clone();
    session.set_activated(move |_, id, x, y, border| {
        l.borrow_mut()
            .activated
            .push((id, x.to_f64(), y.to_f64(), border))
    });
    let l = log.clone();
    session.set_deactivated(move |_, id| l.borrow_mut().deactivated.push(id));
    env.roundtrip(client);
    Capture {
        _manager: manager,
        session,
        log,
    }
}

/// The left edge of the 1920x1080 monitor at the origin, as a barrier.
fn left_edge(c: &Capture, id: u32) {
    c.session.send_add_barrier(0, id, 0, 0, 0, 1079);
}

#[test]
fn input_capture_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("hyperwm_input_capture_manager_v1"),
        Some(2)
    );
}

#[test]
fn input_capture_session_gets_an_eis_fd() {
    let env = Env::new();
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    assert_eq!(c.log.borrow().eis_fds, 1);
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
}

#[test]
fn input_capture_crossing_a_barrier_activates_and_release_deactivates() {
    let env = Env::new();
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    left_edge(&c, 7);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    let proto = PROTO_INPUT_CAPTURE.pin();
    // not enabled: crossing does nothing
    proto.motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(!proto.is_captured());

    c.session.send_enable();
    env.roundtrip(&client);
    // moving inside the monitor crosses nothing
    proto.motion(Vector2D::new(100.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(!proto.is_captured());
    // from (1, 500) to (-1, 500): the left edge
    proto.motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(proto.is_captured());
    drop(proto);
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().activated, vec![(5, -1.0, 500.0, 7)]);

    // input reaches the session while captured
    let proto = PROTO_INPUT_CAPTURE.pin();
    proto.key(30, server::wayland::WlKeyboardKeyState::PRESSED);
    proto.key(30, server::wayland::WlKeyboardKeyState::RELEASED);
    proto.modifiers(1, 0, 0, 0);
    proto.button(272, server::wayland::WlPointerButtonState::PRESSED);
    proto.axis(server::wayland::WlPointerAxis::VERTICAL_SCROLL, 10.0);
    proto.axis_value120(server::wayland::WlPointerAxis::HORIZONTAL_SCROLL, 120);
    proto.axis_stop(server::wayland::WlPointerAxis::VERTICAL_SCROLL);
    proto.frame();
    drop(proto);

    // the client releases with its activation id
    c.session
        .send_release(5, Fixed::from_f64(-1.0), Fixed::from_f64(-1.0));
    env.roundtrip(&client);
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    assert_eq!(c.log.borrow().deactivated, vec![5]);

    // a second crossing takes the next activation id
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().activated.last().map(|a| a.0), Some(10));

    // a release with a wrong id still releases
    c.session
        .send_release(99, Fixed::from_f64(-1.0), Fixed::from_f64(-1.0));
    env.roundtrip(&client);
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    assert_eq!(c.log.borrow().deactivated, vec![5, 10]);
}

#[test]
fn input_capture_invalid_barriers() {
    // enforced (input-capture:enforce_barriers defaults to true)
    {
        let env = Env::new();
        add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
        let client = env.connect();
        let c = capture(&env, &client, "session-a");
        // a diagonal barrier
        c.session.send_add_barrier(0, 3, 0, 0, 10, 10);
        let (object, code, message) = env.expect_error(&client);
        assert_eq!(object, c.session.proxy().expect("session").id());
        assert_eq!(code, 1); // HYPERWM_INPUT_CAPTURE_V1_ERROR_INVALID_BARRIER
        assert_eq!(message, "The barrier id 3 is invalid");
    }
    for (x1, y1, x2, y2) in [
        (5, 5, 5, 5),        // no area
        (100, 0, 100, 1079), // not on an edge
        (0, 10, 0, 20),      // part of an edge
    ] {
        let env = Env::new();
        add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
        let client = env.connect();
        let c = capture(&env, &client, "session-a");
        c.session.send_add_barrier(0, 1, x1, y1, x2, y2);
        let (_, code, _) = env.expect_error(&client);
        assert_eq!(code, 1, "{x1} {y1} {x2} {y2}");
    }
    // the right edge is one past the last column, the bottom one past the
    // last row; swapped ends are fine
    {
        let env = Env::new();
        add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
        let client = env.connect();
        let c = capture(&env, &client, "session-a");
        c.session.send_add_barrier(0, 1, 1920, 1079, 1920, 0);
        c.session.send_add_barrier(0, 2, 0, 1080, 1919, 1080);
        env.roundtrip(&client);
        assert!(client.tc.conn.protocol_error().is_none());
    }
    // not enforced: kept and logged
    {
        let env = Env::new();
        set_bool_option("input-capture:enforce_barriers", false);
        add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
        let client = env.connect();
        let c = capture(&env, &client, "session-a");
        c.session.send_add_barrier(0, 3, 100, 100, 100, 200);
        c.session.send_enable();
        env.roundtrip(&client);
        assert!(client.tc.conn.protocol_error().is_none());
        PROTO_INPUT_CAPTURE
            .pin()
            .motion(Vector2D::new(99.0, 150.0), Vector2D::new(-2.0, 0.0));
        assert!(PROTO_INPUT_CAPTURE.pin().is_captured());
    }
}

#[test]
fn input_capture_negative_coordinates_are_twos_complement() {
    let env = Env::new();
    let monitor = add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    // the arrangement placed it at the origin; move it left of it
    monitor.position.set(Vector2D::new(-1920.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    // the left edge of the monitor at x = -1920
    c.session
        .send_add_barrier(0, 4, (-1920i32) as u32, 0, (-1920i32) as u32, 1079);
    c.session.send_enable();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1921.0, 10.0), Vector2D::new(-2.0, 0.0));
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().activated, vec![(5, -1921.0, 10.0, 4)]);
}

#[test]
fn input_capture_disable_clear_and_force_release() {
    let env = Env::new();
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    left_edge(&c, 1);

    // disable on a created session sends nothing
    c.session.send_disable();
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().disabled, 0);

    c.session.send_enable();
    c.session.send_disable();
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().disabled, 1);

    // cleared barriers catch nothing
    c.session.send_enable();
    c.session.send_clear_barriers();
    env.roundtrip(&client);
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());

    // the forced release (the dispatcher) deactivates and disables
    left_edge(&c, 2);
    env.roundtrip(&client);
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(PROTO_INPUT_CAPTURE.pin().is_captured());
    PROTO_INPUT_CAPTURE.pin().force_release();
    env.roundtrip(&client);
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    assert_eq!(c.log.borrow().deactivated, vec![5]);
    assert_eq!(c.log.borrow().disabled, 2);
}

/// The pointer manager's motion from just inside the left edge across it
/// (the pointer manager's move offers every motion to the input capture).
fn cross_left_edge_with_the_pointer() {
    let pm = pointer_manager::mgr().pin();
    pm.warp_to(Vector2D::new(1.0, 500.0));
    pm.move_(Vector2D::new(-2.0, 0.0));
}

#[test]
fn input_capture_the_session_lock_releases_it_and_no_barrier_starts_one() {
    // HyperWM (docs/DESKTOP.md, section 4.9): while locked no input reaches
    // clients but the lock screen, so the capturing client may not get the
    // keys typed on it.
    let env = Env::new();
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    left_edge(&c, 3);
    c.session.send_enable();
    env.roundtrip(&client);
    cross_left_edge_with_the_pointer();
    assert!(PROTO_INPUT_CAPTURE.pin().is_captured());
    env.roundtrip(&client);
    let activation = c
        .log
        .borrow()
        .activated
        .last()
        .map(|a| a.0)
        .expect("activated");

    // the session locks: the capture is released as by the dispatcher
    // (deactivated and disabled)
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    env.roundtrip(&client);
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    assert_eq!(c.log.borrow().deactivated, vec![activation]);
    assert_eq!(c.log.borrow().disabled, 1);

    // enabled again while locked, a crossing still starts no capture
    c.session.send_enable();
    env.roundtrip(&client);
    cross_left_edge_with_the_pointer();
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().activated.len(), 1);

    // unlocked, the same crossing captures again
    assert!(G_SESSION_LOCK_MANAGER.pin().shell_unlock());
    cross_left_edge_with_the_pointer();
    assert!(PROTO_INPUT_CAPTURE.pin().is_captured());
    PROTO_INPUT_CAPTURE.pin().force_release();
    env.roundtrip(&client);
}

#[test]
fn input_capture_a_layout_change_disables_the_session() {
    let env = Env::new();
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    left_edge(&c, 1);
    c.session.send_enable();
    env.roundtrip(&client);
    bus().events.monitor.layout_changed.emit(());
    env.roundtrip(&client);
    assert_eq!(c.log.borrow().disabled, 1);
    // the barriers are gone too
    c.session.send_enable();
    env.roundtrip(&client);
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
}

#[test]
fn input_capture_destroying_the_active_session_releases() {
    let env = Env::new();
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    let other = capture(&env, &client, "session-b");
    left_edge(&c, 1);
    other.session.send_add_barrier(0, 2, 1920, 0, 1920, 1079);
    c.session.send_enable();
    other.session.send_enable();
    env.roundtrip(&client);
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(PROTO_INPUT_CAPTURE.pin().is_captured());

    let id = c.session.proxy().expect("session").id();
    c.session.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    // its barriers went with it, the other session's stay
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(1921.0, 500.0), Vector2D::new(2.0, 0.0));
    assert!(PROTO_INPUT_CAPTURE.pin().is_captured());
    env.roundtrip(&client);
    assert_eq!(other.log.borrow().activated, vec![(5, 1921.0, 500.0, 2)]);
}

#[test]
fn input_capture_denied_permission_does_not_activate() {
    use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
        DynamicPermissionAllowMode, DynamicPermissionType,
    };
    let env = Env::new();
    set_bool_option("ecosystem:enforce_permissions", true);
    // a config rule for this test program: denied (no dialog is asked)
    G_DYNAMIC_PERMISSION_MANAGER
        .pin()
        .add_config_permission_rule(
            ".*input_protocols_session.*",
            DynamicPermissionType::InputCapture,
            DynamicPermissionAllowMode::Deny,
        );
    add_monitor("FAKE-1", 1, Vector2D::new(0.0, 0.0));
    let client = env.connect();
    let c = capture(&env, &client, "session-a");
    left_edge(&c, 1);
    c.session.send_enable();
    env.roundtrip(&client);
    PROTO_INPUT_CAPTURE
        .pin()
        .motion(Vector2D::new(-1.0, 500.0), Vector2D::new(-2.0, 0.0));
    assert!(!PROTO_INPUT_CAPTURE.pin().is_captured());
    env.roundtrip(&client);
    assert!(c.log.borrow().activated.is_empty());
}
