// HyperWM test (fleet Picture and tools, unit hidden-windows): what the hidden state changes in
// the protocols and managers around it: wlr-foreign-toplevel's minimized state for windows hidden by home or in the
// background (docs/HOME.md section 3, docs/BACKGROUND.md section 4), and the ANR manager's exception for clients
// whose windows are all in the background (docs/BACKGROUND.md section 3.10). On the desktop of the protocol tests (a
// recording window backend, a private display with a client over a socketpair); the ANR tests run as child processes
// of this binary with `hyperwm-dialog` played by the hyperwm-test-dialog helper in a private PATH, as the ANR
// manager's own tests do.
//
// Expected values come from the protocol XML (zwlr_foreign_toplevel_handle_v1's `state` and `done`), the ANR manager
// (one ping and one missed response per tick) and docs/BACKGROUND.md, never from running the code under test.

mod desktop_protocols_support;
mod session_dialog_support;
mod window_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use desktop_protocols_support::{ProtocolGuard, Protocols, u32_array};
use hyperwm_compositor::config::config_value::{ConfigData, flush_caches, set_populate_hook};
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::view::window::window_backend::BackendMetadata;
use hyperwm_compositor::home::hidden_state::{self, HiddenReason};
use hyperwm_compositor::managers::anr_manager::{AnrManager, G_ANR_MANAGER};
use hyperwm_protocols::wlr_foreign_toplevel_management_unstable_v1::ZwlrForeignToplevelHandleV1State;
use hyperwm_test_client::Proxy;
use hyperwm_test_client::client::wlr_foreign_toplevel_management_unstable_v1::{
    CcZwlrForeignToplevelHandleV1, CcZwlrForeignToplevelManagerV1,
    ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::memory::Sp;
use session_dialog_support::{DialogBehaviour, child_runs, run_child};
use window_support::{Desktop, backend_of, map};

// ---------------------------------------------------------------------------
// wlr-foreign-toplevel
// ---------------------------------------------------------------------------

struct ToplevelTest {
    // Dropped before the desktop: the protocols reset before the display.
    _protocols: ProtocolGuard,
    d: Desktop,
}

impl Drop for ToplevelTest {
    fn drop(&mut self) {
        hidden_state::clear();
    }
}

impl ToplevelTest {
    fn new() -> ToplevelTest {
        let d = Desktop::new(&[("misc:initial_workspace_tracking", ConfigData::Int(0))]);
        let protocols = Protocols {
            foreign_toplevel_wlr: true,
            ..Protocols::default()
        }
        .create();
        ToplevelTest {
            _protocols: protocols,
            d,
        }
    }

    fn roundtrip(&self) {
        self.d.client.roundtrip(&self.d.event_loop.display);
    }

    fn mapped(&self, app_id: &str) -> WindowSp {
        let w = self.d.window(app_id, app_id);
        let metadata = BackendMetadata {
            app_id: app_id.to_owned(),
            title: app_id.to_owned(),
            ..BackendMetadata::default()
        };
        *backend_of(&w).metadata.borrow_mut() = metadata.clone();
        backend_of(&w).base.events.metadata_changed.emit(metadata);
        map(&w);
        w
    }
}

/// What one handle received.
#[derive(Default)]
struct HandleLog {
    states: RefCell<Vec<Vec<u32>>>,
    dones: Cell<u32>,
}

type Handles = Rc<RefCell<Vec<(Sp<CcZwlrForeignToplevelHandleV1>, Rc<HandleLog>)>>>;

fn wlr_manager(t: &ToplevelTest) -> (Sp<CcZwlrForeignToplevelManagerV1>, Handles) {
    let (registry, globals) = t.d.client.globals(&t.d.event_loop.display);
    let manager = CcZwlrForeignToplevelManagerV1::new(TestClient::bind(
        &registry,
        &globals,
        &ZWLR_FOREIGN_TOPLEVEL_MANAGER_V1_INTERFACE,
        3,
    ));
    let handles: Handles = Rc::default();
    let h = handles.clone();
    manager.set_toplevel(move |_, proxy: &Proxy| {
        let handle = CcZwlrForeignToplevelHandleV1::new(proxy.clone());
        let l = Rc::new(HandleLog::default());
        let x = l.clone();
        handle.set_state(move |_, state| x.states.borrow_mut().push(u32_array(state)));
        let x = l.clone();
        handle.set_done(move |_| x.dones.set(x.dones.get() + 1));
        h.borrow_mut().push((handle, l));
    });
    t.roundtrip();
    std::mem::forget(registry);
    (manager, handles)
}

const MINIMIZED: u32 = ZwlrForeignToplevelHandleV1State::MINIMIZED.0;

#[test]
fn hidden_windows_are_minimized_for_task_bars_and_come_back_unminimized() {
    let t = ToplevelTest::new();
    let a = t.mapped("org.example.a");
    let b = t.mapped("org.example.b");
    let (_manager, handles) = wlr_manager(&t);
    assert_eq!(handles.borrow().len(), 2);
    let log_a = handles.borrow()[0].1.clone();
    let log_b = handles.borrow()[1].1.clone();
    assert!(
        !log_a
            .states
            .borrow()
            .iter()
            .flatten()
            .any(|s| *s == MINIMIZED)
    );

    // Home: minimized, with a done.
    let dones = log_a.dones.get();
    hidden_state::set_reason(&a, HiddenReason::Home, true, false);
    t.roundtrip();
    assert_eq!(log_a.states.borrow().last(), Some(&vec![MINIMIZED]));
    assert!(log_a.dones.get() > dones);

    // Back: the same state again without it.
    hidden_state::set_reason(&a, HiddenReason::Home, false, false);
    t.roundtrip();
    assert!(
        !log_a
            .states
            .borrow()
            .last()
            .expect("a state")
            .contains(&MINIMIZED)
    );

    // The background too; both reasons keep it minimized until the last one goes.
    hidden_state::set_reason(&b, HiddenReason::Background, true, false);
    hidden_state::set_reason(&b, HiddenReason::Home, true, false);
    t.roundtrip();
    assert!(
        log_b
            .states
            .borrow()
            .last()
            .expect("a state")
            .contains(&MINIMIZED)
    );
    hidden_state::set_reason(&b, HiddenReason::Home, false, false);
    t.roundtrip();
    assert!(
        log_b
            .states
            .borrow()
            .last()
            .expect("a state")
            .contains(&MINIMIZED)
    );
    hidden_state::set_reason(&b, HiddenReason::Background, false, false);
    t.roundtrip();
    assert!(
        !log_b
            .states
            .borrow()
            .last()
            .expect("a state")
            .contains(&MINIMIZED)
    );
}

#[test]
fn a_window_hidden_before_a_task_bar_binds_is_announced_minimized() {
    let t = ToplevelTest::new();
    let a = t.mapped("org.example.a");
    hidden_state::set_reason(&a, HiddenReason::Background, true, false);
    let (_manager, handles) = wlr_manager(&t);
    let log_a = handles.borrow()[0].1.clone();
    assert_eq!(*log_a.states.borrow(), vec![vec![MINIMIZED]]);
    assert_eq!(log_a.dones.get(), 1);
}

// ---------------------------------------------------------------------------
// The ANR manager
// ---------------------------------------------------------------------------

const SUITE: &str = "hidden-anr";

/// The desktop with the ANR manager made as at startup, `misc:anr_missed_pings` 1.
struct AnrTest {
    d: Option<Desktop>,
}

impl AnrTest {
    fn new() -> AnrTest {
        let d = Desktop::new(&[
            ("misc:anr_missed_pings", ConfigData::Int(1)),
            ("general:locale", ConfigData::String("en_US".to_string())),
        ]);
        G_ANR_MANAGER.set(AnrManager::create());
        AnrTest { d: Some(d) }
    }

    fn d(&self) -> &Desktop {
        self.d.as_ref().expect("the desktop")
    }

    fn open(&self, app_id: &str, pid: i32) -> WindowSp {
        let w = self.d().window_with(|b| {
            let mut m = b.metadata.borrow_mut();
            m.app_id = app_id.to_string();
            m.title = app_id.to_string();
            drop(m);
            b.pid.set(pid);
        });
        let metadata = backend_of(&w).metadata.borrow().clone();
        backend_of(&w).base.events.metadata_changed.emit(metadata);
        map(&w);
        w
    }

    /// on_tick, as the timer calls it.
    fn tick(&self) {
        let timer = G_ANR_MANAGER.pin().timer();
        timer.call(timer.clone());
    }
}

impl Drop for AnrTest {
    fn drop(&mut self) {
        G_ANR_MANAGER.reset();
        hidden_state::clear();
        hyperwm_compositor::home::background::reset();
        hyperwm_compositor::desktop::state::window_state::window_state().clear();
        let d = self.d.take();
        drop(d);
        set_populate_hook(None);
        flush_caches();
    }
}

#[test]
fn the_anr_manager_skips_clients_whose_windows_are_all_in_the_background() {
    run_child(
        SUITE,
        "anr_background_child",
        "background",
        DialogBehaviour {
            present: true,
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn anr_background_child() {
    if !child_runs(SUITE, "background") {
        return;
    }
    let t = AnrTest::new();
    assert!(G_ANR_MANAGER.pin().active());
    let a = t.open("org.example.frozen", 5100);
    let data = G_ANR_MANAGER.pin().data()[0].clone();

    // In front: pinged and counted.
    t.tick();
    assert_eq!(backend_of(&a).pings.get(), 1);
    assert_eq!(data.missed_responses.get(), 1);

    // Every window in the background (possibly frozen): no ping, no count, no dialog.
    hidden_state::set_reason(&a, HiddenReason::Background, true, false);
    for _ in 0..5 {
        t.tick();
    }
    assert_eq!(backend_of(&a).pings.get(), 1);
    assert_eq!(data.missed_responses.get(), 1);
    assert!(!data.dialog_box.get().valid());
    assert!(!G_ANR_MANAGER.pin().is_not_responding(&a));

    // A window hidden only for home does not count as the background: the client is pinged.
    let b = t.open("org.example.frozen", 5100);
    hidden_state::set_reason(&b, HiddenReason::Home, true, false);
    t.tick();
    assert_eq!(backend_of(&b).pings.get() + backend_of(&a).pings.get(), 2);
}

#[test]
fn a_thawed_client_starts_with_a_fresh_count_of_missed_pings() {
    run_child(
        SUITE,
        "anr_thaw_child",
        "thaw",
        DialogBehaviour {
            present: true,
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn anr_thaw_child() {
    if !child_runs(SUITE, "thaw") {
        return;
    }
    let t = AnrTest::new();
    let a = t.open("org.example.frozen", 5200);
    let data = G_ANR_MANAGER.pin().data()[0].clone();
    t.tick();
    assert_eq!(data.missed_responses.get(), 1);
    hidden_state::set_reason(&a, HiddenReason::Background, true, false);
    hyperwm_compositor::home::background::set_frozen(5200, true);
    // Thawed: the count starts afresh.
    hyperwm_compositor::home::background::set_frozen(5200, false);
    assert_eq!(data.missed_responses.get(), 0);
}
