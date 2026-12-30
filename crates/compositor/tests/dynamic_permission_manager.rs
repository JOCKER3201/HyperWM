// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of the dynamic permission manager
// (src/managers/permissions/dynamic_permission_manager.rs).
// Expected values come from the manager, the English texts
// of the i18n engine (`general:locale` is set to en_US) and
// the async dialog box's call of `hyperwm-dialog`, played by the
// hyperwm-test-dialog helper in a private PATH (tests/session_dialog_support).
//
// Clients are in-process Wayland clients over socketpairs, so their binary
// (binary_name_for_wl_client, /proc/<pid>/exe of the client's pid) is this test
// binary.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod session_dialog_support;
mod window_support;

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode as Mode, DynamicPermissionManager, DynamicPermissionRuleSource,
    DynamicPermissionType as Perm, G_DYNAMIC_PERMISSION_MANAGER, SPECIAL_PID_TYPE_CONFIG,
    SPECIAL_PID_TYPE_NONE,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::memory::{Pinned, make_unique};
use session_dialog_support::{DialogBehaviour, child_runs, recorded_prompts, run_child};
use window_support::{LoopFixture, serve_options};

const SUITE: &str = "permissions";

/// The English texts of the i18n engine.
const DENY: &str = "Deny";
const ALLOW: &str = "Allow";
const ALLOW_AND_REMEMBER: &str = "Allow and remember";
const ALLOW_ONCE: &str = "Allow once";
const TITLE: &str = "Permission request";
const PERSISTENCE_HINT: &str =
    "Hint: you can set persistent rules for these in the HyperWM config file.";

/// The manager of a test, with permission control on (or as `overrides`
/// say), the English texts and an event loop for the dialogs.
struct PermissionTest {
    _options: HashMap<String, ConfigSlotRef>,
    event_loop: LoopFixture,
}

impl PermissionTest {
    fn new(overrides: &[(&'static str, ConfigData)]) -> PermissionTest {
        let mut all = vec![
            ("ecosystem:enforce_permissions", ConfigData::Bool(true)),
            ("general:locale", ConfigData::String("en_US".to_string())),
        ];
        all.extend_from_slice(overrides);
        let options = serve_options(&all);
        let event_loop = LoopFixture::new();
        G_DYNAMIC_PERMISSION_MANAGER.set(make_unique(DynamicPermissionManager::new()));
        PermissionTest {
            _options: options,
            event_loop,
        }
    }

    fn mgr(&self) -> Pinned<DynamicPermissionManager> {
        G_DYNAMIC_PERMISSION_MANAGER.pin()
    }

    /// An in-process client.
    fn client(&self) -> TestClient {
        TestClient::connect(&self.event_loop.display)
    }

    /// Runs the event loop until `done` holds (ten seconds at most).
    fn run_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            self.event_loop.event_loop.dispatch(50).expect("dispatch");
        }
    }
}

impl Drop for PermissionTest {
    fn drop(&mut self) {
        G_DYNAMIC_PERMISSION_MANAGER.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

/// This test binary's path, as binary_name_for_pid reads it.
fn own_binary() -> String {
    std::fs::canonicalize(format!("/proc/{}/exe", std::process::id()))
        .expect("own binary")
        .to_string_lossy()
        .into_owned()
}

/// A regex matching exactly `text`.
fn exact(text: &str) -> String {
    regex::escape(text)
}

fn own_pid() -> i32 {
    std::process::id() as i32
}

// --- without permission control or without a dialog ---

#[test]
fn without_enforcement_everything_is_allowed() {
    let t = PermissionTest::new(&[("ecosystem:enforce_permissions", ConfigData::Bool(false))]);
    let c = t.client();
    t.mgr()
        .add_config_permission_rule(".*", Perm::Screencopy, Mode::Deny);
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Allow
    );
    assert_eq!(
        t.mgr().client_permission_mode(None, Perm::CursorPos),
        Mode::Allow
    );
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "kbd", Perm::Keyboard),
        Mode::Allow
    );
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "x.so", Perm::Plugin),
        Mode::Allow
    );
    // nothing was asked
    assert_eq!(t.mgr().rules().len(), 1);
}

#[test]
fn config_rules_decide_by_the_clients_binary() {
    let t = PermissionTest::new(&[]);
    let c = t.client();
    let binary = own_binary();
    t.mgr()
        .add_config_permission_rule(&exact(&binary), Perm::Screencopy, Mode::Allow);
    t.mgr()
        .add_config_permission_rule(&exact(&binary), Perm::CursorPos, Mode::Deny);

    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Allow
    );
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::CursorPos),
        Mode::Deny
    );
    // RE2::FullMatch: a pattern matching only a part of the path does not count
    t.mgr().clear_config_permissions();
    t.mgr()
        .add_config_permission_rule("hyperwm", Perm::Screencopy, Mode::Allow);
    t.mgr()
        .add_config_permission_rule(".*/[^/]+", Perm::CursorPos, Mode::Deny);
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::CursorPos),
        Mode::Deny
    );
    // (the partial "hyperwm" rule would ask; asking runs a dialog, which only
    // the child tests with a private PATH do)
    assert_eq!(t.mgr().config_rules().len(), 2);
    assert_eq!(t.mgr().config_rules()[0].binary_path, "hyperwm");
    assert_eq!(t.mgr().config_rules()[0].type_, Perm::Screencopy);
    assert_eq!(t.mgr().config_rules()[1].mode, Mode::Deny);
}

#[test]
fn keyboards_are_allowed_unless_a_rule_says_otherwise() {
    let t = PermissionTest::new(&[]);
    // no rule: keyboards are allow by default
    assert_eq!(
        t.mgr().client_permission_mode_with_string(
            0,
            "at-translated-set-2-keyboard",
            Perm::Keyboard
        ),
        Mode::Allow
    );
    // the key is matched against the rule (pid 0: no binary)
    t.mgr()
        .add_config_permission_rule("virtual-.*", Perm::Keyboard, Mode::Deny);
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "virtual-keyboard-1", Perm::Keyboard),
        Mode::Deny
    );
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "usb-keyboard", Perm::Keyboard),
        Mode::Allow
    );
    // a rule of another type does not count
    t.mgr()
        .add_config_permission_rule("usb-.*", Perm::Plugin, Mode::Deny);
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "usb-keyboard", Perm::Keyboard),
        Mode::Allow
    );
    // with a pid the binary is matched too
    t.mgr()
        .add_config_permission_rule(&exact(&own_binary()), Perm::Keyboard, Mode::Deny);
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "usb-keyboard", Perm::Keyboard),
        Mode::Deny
    );
    // no rule was added by asking
    assert!(
        t.mgr()
            .rules()
            .iter()
            .all(|r| r.source() == DynamicPermissionRuleSource::Config)
    );
}

#[test]
fn the_enums_and_special_pids() {
    assert_eq!(Perm::Unknown as u8, 0);
    assert_eq!(Perm::Screencopy as u8, 1);
    assert_eq!(Perm::Plugin as u8, 2);
    assert_eq!(Perm::Keyboard as u8, 3);
    assert_eq!(Perm::CursorPos as u8, 4);
    assert_eq!(Perm::InputCapture as u8, 5);
    assert_eq!(Mode::Unknown as u8, 0);
    assert_eq!(Mode::Deny as u8, 1);
    assert_eq!(Mode::Ask as u8, 2);
    assert_eq!(Mode::Allow as u8, 3);
    assert_eq!(Mode::Pending as u8, 4);
    assert_eq!(SPECIAL_PID_TYPE_CONFIG, -3);
    assert_eq!(SPECIAL_PID_TYPE_NONE, -2);
}

#[test]
fn without_a_dialog_permission_control_is_disabled_for_the_request() {
    run_child(
        SUITE,
        "without_a_dialog_child",
        "absent",
        DialogBehaviour::default(),
    );
}

#[test]
fn without_a_dialog_child() {
    if !child_runs(SUITE, "absent") {
        return;
    }
    let t = PermissionTest::new(&[]);
    let c = t.client();

    // no rule: asked; hyperwm-dialog is missing, so the new rule allows
    // ("Disabling permission control..."), but this call says pending
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Pending
    );
    let rules = t.mgr().rules();
    assert_eq!(rules.len(), 1);
    assert_eq!(rules[0].source(), DynamicPermissionRuleSource::RuntimeUser);
    assert_eq!(rules[0].allow_mode(), Mode::Allow);
    assert!(rules[0].client().as_ref() == Some(&c.server_client));
    assert!(rules[0].dialog_box().is_null());
    // the client's rule is cached: allowed now
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Allow
    );
    // no promise without a dialog
    assert!(
        t.mgr()
            .promise_for_client(Some(&c.server_client), Perm::Screencopy)
            .is_null()
    );

    // a key with a pid: cached by key and pid
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "x.so", Perm::Plugin),
        Mode::Pending
    );
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "x.so", Perm::Plugin),
        Mode::Allow
    );
    let rule = t.mgr().rules().last().cloned().expect("the plugin rule");
    assert_eq!(rule.key_string(), "x.so");
    assert_eq!(rule.pid(), own_pid());
    // pid 0 is never cached: asked each time
    let before = t.mgr().rules().len();
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "y.so", Perm::Plugin),
        Mode::Pending
    );
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "y.so", Perm::Plugin),
        Mode::Pending
    );
    assert_eq!(t.mgr().rules().len(), before + 2);

    // a config rule in "ask" mode asks for the key
    t.mgr()
        .add_config_permission_rule("ask-.*", Perm::Plugin, Mode::Ask);
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "ask-me.so", Perm::Plugin),
        Mode::Pending
    );
    assert_eq!(
        t.mgr().rules().last().expect("asked").key_string(),
        "ask-me.so"
    );

    // clear_config_permissions keeps the user's rules
    let users = t.mgr().rules().len() - 1;
    t.mgr().clear_config_permissions();
    assert_eq!(t.mgr().rules().len(), users);

    // the client goes: its rules go with it (the client's destroy listener)
    c.server_client.destroy();
    assert!(t.mgr().rules().iter().all(|r| r.client().is_none()));
}

// --- prompts ---

#[test]
fn allow_once_for_a_client_is_not_remembered() {
    run_child(
        SUITE,
        "allow_once_child",
        "allow-once",
        DialogBehaviour {
            present: true,
            button: Some(2),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn allow_once_child() {
    if !child_runs(SUITE, "allow-once") {
        return;
    }
    let t = PermissionTest::new(&[]);
    let c = t.client();

    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Pending
    );
    let rule = t.mgr().rules()[0].clone();
    assert_eq!(rule.allow_mode(), Mode::Pending);
    assert!(rule.dialog_box().valid());
    // asked again while the prompt is open: pending, no second prompt
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Pending
    );
    assert_eq!(t.mgr().rules().len(), 1);

    // an external promise, only one per rule
    let promise = t
        .mgr()
        .promise_for_client(Some(&c.server_client), Perm::Screencopy);
    assert!(promise.valid());
    assert!(
        t.mgr()
            .promise_for_client(Some(&c.server_client), Perm::Screencopy)
            .is_null()
    );
    let answer = Rc::new(RefCell::new(None));
    let a = answer.clone();
    promise.then(move |r| {
        assert!(!r.has_error());
        *a.borrow_mut() = Some(r.result());
    });

    t.run_until("the answer", || answer.borrow().is_some());
    assert_eq!(*answer.borrow(), Some(Mode::Allow));
    assert_eq!(rule.allow_mode(), Mode::Allow);
    // "Allow once" does not remember the binary
    assert_eq!(rule.binary_path(), "");
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Allow
    );

    // another client of the same binary is asked again
    let c2 = t.client();
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c2.server_client), Perm::Screencopy),
        Mode::Pending
    );
    let second = t.mgr().rules()[1].clone();
    t.run_until("the second answer", || second.allow_mode() != Mode::Pending);

    // the prompt: the binary's name, the persistence hint and three buttons
    let name = own_binary().rsplit('/').next().expect("name").to_string();
    let prompts = recorded_prompts(SUITE, "allow-once");
    assert_eq!(prompts.len(), 2);
    assert_eq!(prompts[0].title, TITLE);
    assert_eq!(
        prompts[0].text,
        format!(
            "An application <b>{name}</b> is trying to capture your screen.\n\nDo you want to allow it to?<br/><br/><i>{PERSISTENCE_HINT}</i>"
        )
    );
    assert_eq!(
        prompts[0].buttons,
        format!("{DENY};{ALLOW_AND_REMEMBER};{ALLOW_ONCE}")
    );
}

#[test]
fn deny_is_remembered_for_the_binary() {
    run_child(
        SUITE,
        "deny_child",
        "deny",
        DialogBehaviour {
            present: true,
            button: Some(0),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn deny_child() {
    if !child_runs(SUITE, "deny") {
        return;
    }
    let t = PermissionTest::new(&[]);
    let c = t.client();

    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::CursorPos),
        Mode::Pending
    );
    let rule = t.mgr().rules()[0].clone();
    t.run_until("the answer", || rule.allow_mode() != Mode::Pending);
    assert_eq!(rule.allow_mode(), Mode::Deny);
    assert_eq!(rule.binary_path(), own_binary());
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::CursorPos),
        Mode::Deny
    );

    // another client of the same binary: denied by the remembered binary path
    let c2 = t.client();
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c2.server_client), Perm::CursorPos),
        Mode::Deny
    );
    // another permission is asked
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c2.server_client), Perm::InputCapture),
        Mode::Pending
    );
    let rule2 = t.mgr().rules().last().cloned().expect("asked");
    t.run_until("the answer", || rule2.allow_mode() != Mode::Pending);

    let name = own_binary().rsplit('/').next().expect("name").to_string();
    let prompts = recorded_prompts(SUITE, "deny");
    assert_eq!(prompts.len(), 2);
    assert!(prompts[0].text.starts_with(&format!(
        "An application <b>{name}</b> is trying to capture your cursor position."
    )));
    assert!(prompts[1].text.starts_with(&format!(
        "An application <b>{name}</b> is trying to capture your inputs."
    )));
}

#[test]
fn allow_and_remember_holds_for_the_binary() {
    run_child(
        SUITE,
        "allow_and_remember_child",
        "remember",
        DialogBehaviour {
            present: true,
            button: Some(1),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn allow_and_remember_child() {
    if !child_runs(SUITE, "remember") {
        return;
    }
    let t = PermissionTest::new(&[]);
    let c = t.client();

    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Pending
    );
    let rule = t.mgr().rules()[0].clone();
    t.run_until("the answer", || rule.allow_mode() != Mode::Pending);
    assert_eq!(rule.allow_mode(), Mode::Allow);
    assert_eq!(rule.binary_path(), own_binary());

    // a new client of the binary is allowed without a prompt
    let c2 = t.client();
    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c2.server_client), Perm::Screencopy),
        Mode::Allow
    );
    assert_eq!(recorded_prompts(SUITE, "remember").len(), 1);
    // the promise of an answered rule is gone
    assert!(
        t.mgr()
            .promise_for_client(Some(&c.server_client), Perm::Screencopy)
            .is_null()
    );
}

#[test]
fn a_key_gets_deny_and_allow() {
    run_child(
        SUITE,
        "a_key_child",
        "key",
        DialogBehaviour {
            present: true,
            button: Some(1),
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn a_key_child() {
    if !child_runs(SUITE, "key") {
        return;
    }
    let t = PermissionTest::new(&[]);

    // a plugin of a process: the process's binary and the plugin in the text
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "/opt/plugins/x.so", Perm::Plugin),
        Mode::Pending
    );
    let by_pid = t
        .mgr()
        .promise_for_pid(own_pid(), "/opt/plugins/x.so", Perm::Plugin);
    assert!(by_pid.valid());
    // the rule's external promise is taken
    assert!(
        t.mgr()
            .promise_for_key("/opt/plugins/x.so", Perm::Plugin)
            .is_null()
    );
    let answer = Rc::new(RefCell::new(None));
    let a = answer.clone();
    by_pid.then(move |r| *a.borrow_mut() = Some(r.result()));
    t.run_until("the answer", || answer.borrow().is_some());
    assert_eq!(*answer.borrow(), Some(Mode::Allow));
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(own_pid(), "/opt/plugins/x.so", Perm::Plugin),
        Mode::Allow
    );

    // the configuration's plugins (SPECIAL_PID_TYPE_CONFIG) are named "config"
    assert_eq!(
        t.mgr().client_permission_mode_with_string(
            SPECIAL_PID_TYPE_CONFIG,
            "/opt/plugins/y.so",
            Perm::Plugin
        ),
        Mode::Pending
    );
    let by_key = t.mgr().promise_for_key("/opt/plugins/y.so", Perm::Plugin);
    assert!(by_key.valid());
    let answer = Rc::new(RefCell::new(None));
    let a = answer.clone();
    by_key.then(move |r| *a.borrow_mut() = Some(r.result()));
    t.run_until("the answer", || answer.borrow().is_some());
    assert_eq!(*answer.borrow(), Some(Mode::Allow));

    // a keyboard that a rule says to ask for
    t.mgr()
        .add_config_permission_rule("new-.*", Perm::Keyboard, Mode::Ask);
    assert_eq!(
        t.mgr()
            .client_permission_mode_with_string(0, "new-keyboard", Perm::Keyboard),
        Mode::Pending
    );
    let kb = t.mgr().rules().last().cloned().expect("keyboard rule");
    t.run_until("the answer", || kb.allow_mode() != Mode::Pending);

    let name = own_binary().rsplit('/').next().expect("name").to_string();
    let prompts = recorded_prompts(SUITE, "key");
    assert_eq!(prompts.len(), 3);
    // no client: Deny and Allow, no persistence hint; the app is the binary's full path
    assert_eq!(prompts[0].buttons, format!("{DENY};{ALLOW}"));
    assert_eq!(
        prompts[0].text,
        format!(
            "An application <b>{}</b> is trying to load a plugin: <b>/opt/plugins/x.so</b>.\n\nDo you want to allow it to?",
            own_binary()
        )
    );
    assert!(!name.is_empty());
    assert_eq!(
        prompts[1].text,
        "An application <b>config</b> is trying to load a plugin: <b>/opt/plugins/y.so</b>.\n\nDo you want to allow it to?"
    );
    assert_eq!(
        prompts[2].text,
        "A new keyboard has been detected: <b>new-keyboard</b>.\n\nDo you want to allow it to operate?"
    );
}

#[test]
fn a_removed_rule_kills_its_open_prompt() {
    run_child(
        SUITE,
        "a_removed_rule_child",
        "hang",
        DialogBehaviour {
            present: true,
            hang: true,
            ..DialogBehaviour::default()
        },
    );
}

#[test]
fn a_removed_rule_child() {
    if !child_runs(SUITE, "hang") {
        return;
    }
    let t = PermissionTest::new(&[]);
    let c = t.client();

    assert_eq!(
        t.mgr()
            .client_permission_mode(Some(&c.server_client), Perm::Screencopy),
        Mode::Pending
    );
    let dialog = t.mgr().rules()[0].dialog_box();
    assert!(dialog.valid());
    t.run_until("the dialog to start", || dialog.get_pid() > 0);
    assert!(dialog.is_running());

    // dropping the dynamic permission rule kills the prompt that is still open; the box
    // stops running once the event loop sees the dialog's end (it would
    // otherwise hang for a minute)
    let started = Instant::now();
    t.mgr().remove_rules_for_client(Some(&c.server_client));
    assert!(t.mgr().rules().is_empty());
    t.run_until("the killed dialog to end", || !dialog.is_running());
    assert!(started.elapsed() < Duration::from_secs(30));
}
