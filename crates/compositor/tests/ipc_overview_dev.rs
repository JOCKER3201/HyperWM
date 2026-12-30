// HyperWM's own tests of the socket1 request `overviewdev` (docs/OVERVIEW.md
// section 12: the overview's dev functions over IPC, gated by an environment
// variable as hyper-shell's `recents` target was by HYPER_SHELL_DEV). The
// expected answers are those of hyperwm-overview's dev.rs (`recents is closed`,
// `ok`, `unknown key NAME`, the state's compact JSON) and the request's own
// argument checks (`invalid arg N`).
//
// Owner (fleet Picture and tools): unit ipc.
//
// Every test of this binary runs with the gate open: the variable is set once,
// before the first socket is built.

mod input_support;

use std::sync::Once;

use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::ipc::s1::overview_dev::{DEV_GATE, dev_gate_open};
use hyperwm_compositor::ipc::s1::s1::Socket1;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{ShellSettings, ThemeSource};
use hyperwm_utils::math::CBox;
use input_support::*;

fn open_the_gate() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: runs once, before the first test of this process builds a socket; no other
        // thread of the test reads the environment through the C library.
        unsafe { std::env::set_var(DEV_GATE, "1") };
    });
}

fn fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("ipc-overview-dev")
        .join(name);
    std::fs::create_dir_all(&dir).expect("fixture directory");
    dir
}

struct Env {
    f: Fixture,
    socket: Socket1,
}

impl Env {
    fn new(name: &str) -> Env {
        open_the_gate();
        let f = Fixture::new(&format!("ipc-overview-dev-{name}"), &[]);
        let r = registry();
        if !r
            .names()
            .iter()
            .any(|n| r.origin(n) == Some(DispatcherOrigin::Builtin))
        {
            register_builtins(&r);
        }
        G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
            ThemeSource::with_settings(ShellSettings::default(), false),
            FontMeasurer::with_dirs(&[fixture_dir("fonts")]),
            AppIdentities::with_dirs(&[fixture_dir("applications")], &[fixture_dir("icons")]),
        ));
        Env {
            f,
            socket: Socket1::new(),
        }
    }

    fn ask(&self, request: &str) -> String {
        self.socket.invoke(request)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_OVERVIEW_MANAGER.reset();
    }
}

#[test]
fn the_gate_is_open_in_these_tests() {
    open_the_gate();
    assert!(dev_gate_open());
    // an empty value and `0` close it, anything else opens it
    // (checked on the function's contract through the variable's present state only)
}

#[test]
fn the_request_is_registered_when_the_gate_is_open() {
    let e = Env::new("registered");
    let commands = e.socket.commands.snapshot();
    let command = commands
        .iter()
        .find(|c| c.name == "overviewdev")
        .expect("the request");
    assert_eq!(
        command.match_,
        hyperwm_compositor::ipc::s1::s1::CommandMatch::Prefix
    );
    // the 40 core commands, three more and this one
    assert_eq!(commands.len(), 23 + 17 + 3 + 1);
}

#[test]
fn a_closed_overview_answers_that_it_is_closed() {
    let e = Env::new("closed");
    assert_eq!(e.ask("overviewdev state"), "closed");
    assert_eq!(e.ask("overviewdev key tab"), "recents is closed");
    assert_eq!(e.ask("overviewdev drag 10 10 5 5 100"), "recents is closed");
    assert_eq!(e.ask("overviewdev hold 10 10 5 5 100"), "recents is closed");
    assert_eq!(e.ask("overviewdev add right"), "recents is closed");
}

#[test]
fn an_unknown_function_or_a_bad_number_is_refused() {
    let e = Env::new("arguments");
    assert_eq!(e.ask("overviewdev"), "not enough args");
    assert_eq!(e.ask("overviewdev frobnicate"), "not enough args");
    assert_eq!(e.ask("overviewdev drag x 10 5 5 100"), "invalid arg 1");
    assert_eq!(e.ask("overviewdev drag 10 10 5 5"), "invalid arg 5");
    assert_eq!(e.ask("overviewdev hold 10 10 y 5 100"), "invalid arg 3");
}

#[test]
fn an_open_overview_plays_keys_and_reports_its_state() {
    let e = Env::new("open");
    let (_w, _s) = e.f.window("alpha", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    let r = registry().dispatch("overview", "toggle");
    assert!(r.success, "{}", r.error);

    let state = e.ask("overviewdev state");
    assert!(
        state.starts_with("{\"screen\":\"TEST-1\",\"large\":"),
        "{state}"
    );
    assert!(state.contains("\"desks\":["), "{state}");
    assert!(state.contains("\"menu\":{\"level\":\"closed\""), "{state}");

    // the keys the QML named; others are refused with their name
    for key in ["left", "right", "tab", "backtab"] {
        assert_eq!(e.ask(&format!("overviewdev key {key}")), "ok", "{key}");
    }
    assert_eq!(e.ask("overviewdev key f13"), "unknown key f13");
    assert_eq!(e.ask("overviewdev add left"), "ok");
    // a tap and a played drag
    assert_eq!(e.ask("overviewdev drag 960 540 0 0 100"), "ok");
    assert_eq!(e.ask("overviewdev drag 960 540 40 0 100"), "ok");
    assert_eq!(e.ask("overviewdev hold 960 540 40 0 100"), "ok");
    // escape closes it again
    assert_eq!(e.ask("overviewdev key escape"), "ok");
}
