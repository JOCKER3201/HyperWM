// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests (unit protocols-input): the keyboard and text protocols
// through in-process clients over socketpairs. The virtual keyboard,
// keyboard-shortcuts-inhibit, text-input-v3 (where an enable on an enabled
// text input resets it), text-input-v1's
// events and input-method-v2 (the input method, its popups and its keyboard
// grab): binds, every request, the events, the protocol errors and the
// lifetime of each object. Expected values come from
// the implementations in src/protocols (virtual keyboard, shortcuts inhibit,
// text-input-v3, text-input-v1 and input-method-v2) and the protocol
// XMLs.

mod protocols_input_support;

use std::os::fd::AsFd;

use protocols_input_support::*;

use hyperwm_compositor::config::manager::config_value_name;
use hyperwm_compositor::config::typed_values::{ConfigBool, IConfigValue};
use hyperwm_compositor::devices::i_keyboard::{
    IKeyboard, KeyboardKeyEvent, KeyboardModifiersEvent, KeyboardModifiersState,
};
use hyperwm_compositor::devices::virtual_keyboard::VirtualKeyboard;
use hyperwm_compositor::protocols::input_method_v2::{InputMethodPopupV2, InputMethodV2};
use hyperwm_compositor::protocols::text_input_v1::TextInputV1;
use hyperwm_compositor::protocols::text_input_v3::TextInputV3;
use hyperwm_compositor::protocols::virtual_keyboard::VirtualKeyboardV1Resource;
use hyperwm_test_client::client::input_method_unstable_v2::{
    CcZwpInputMethodKeyboardGrabV2, CcZwpInputMethodManagerV2, CcZwpInputMethodV2,
    CcZwpInputPopupSurfaceV2,
};
use hyperwm_test_client::client::keyboard_shortcuts_inhibit_unstable_v1::{
    CcZwpKeyboardShortcutsInhibitManagerV1, CcZwpKeyboardShortcutsInhibitorV1,
};
use hyperwm_test_client::client::text_input_unstable_v1::{
    CcZwpTextInputManagerV1, CcZwpTextInputV1, ZwpTextInputV1PreeditStyle,
};
use hyperwm_test_client::client::text_input_unstable_v3::{
    CcZwpTextInputManagerV3, CcZwpTextInputV3, ZwpTextInputV3ChangeCause,
    ZwpTextInputV3ContentHint, ZwpTextInputV3ContentPurpose,
};
use hyperwm_test_client::client::virtual_keyboard_unstable_v1::{
    CcZwpVirtualKeyboardManagerV1, CcZwpVirtualKeyboardV1,
};
use hyperwm_utils::memory::make_unique as mk_unique;

/// A self-contained XKB keymap (no include files): two keys, one type.
const KEYMAP: &str = "xkb_keymap {\n\
    xkb_keycodes \"test\" { minimum = 8; maximum = 255; <AE01> = 10; <LFSH> = 50; };\n\
    xkb_types \"test\" { type \"ONE_LEVEL\" { modifiers = none; level_name[Level1] = \"Any\"; }; };\n\
    xkb_compat \"test\" { };\n\
    xkb_symbols \"test\" { key <AE01> { [ 1 ] }; key <LFSH> { [ Shift_L ] }; };\n\
};\n";

/// A memfd holding `text` with a trailing NUL, as clients send keymaps.
fn keymap_fd(text: &str) -> (std::os::fd::OwnedFd, u32) {
    let fd = rustix::fs::memfd_create("keymap", rustix::fs::MemfdFlags::CLOEXEC).expect("memfd");
    let mut bytes = text.as_bytes().to_vec();
    bytes.push(0);
    rustix::io::write(&fd, &bytes).expect("write keymap");
    (fd, bytes.len() as u32)
}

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

// ---------------------------------------------------------------------------
// virtual keyboard
// ---------------------------------------------------------------------------

#[derive(Default)]
struct VkLog {
    keys: Vec<KeyboardKeyEvent>,
    mods: Vec<KeyboardModifiersEvent>,
    keymaps: u32,
    destroys: u32,
}

struct Vk {
    _manager: Sp<CcZwpVirtualKeyboardManagerV1>,
    vk: Sp<CcZwpVirtualKeyboardV1>,
    server: Sp<VirtualKeyboardV1Resource>,
    log: Rc<RefCell<VkLog>>,
    _listeners: Vec<ListenerHandle>,
}

fn virtual_keyboard(env: &Env, client: &Client) -> Vk {
    let seat = client.seat();
    let created: Rc<RefCell<Option<Sp<VirtualKeyboardV1Resource>>>> = Rc::new(RefCell::new(None));
    let c = created.clone();
    let _new = PROTO_VIRTUAL_KEYBOARD
        .pin()
        .events
        .new_keyboard
        .listen(move |k| *c.borrow_mut() = Some(k.clone()));
    let manager = CcZwpVirtualKeyboardManagerV1::new(client.bind(
        &client::virtual_keyboard_unstable_v1::ZWP_VIRTUAL_KEYBOARD_MANAGER_V1_INTERFACE,
        1,
    ));
    let vk = CcZwpVirtualKeyboardV1::new(
        manager
            .send_create_virtual_keyboard(&seat)
            .expect("create_virtual_keyboard"),
    );
    env.roundtrip(client);
    let server = created.borrow().clone().expect("new_keyboard emitted");
    let log = Rc::new(RefCell::new(VkLog::default()));
    let mut listeners = Vec::new();
    let l = log.clone();
    listeners.push(
        server
            .events
            .key
            .listen(move |e| l.borrow_mut().keys.push(*e)),
    );
    let l = log.clone();
    listeners.push(
        server
            .events
            .modifiers
            .listen(move |e| l.borrow_mut().mods.push(*e)),
    );
    let l = log.clone();
    listeners.push(server.events.keymap.listen(move |e| {
        assert!(e.keymap.is_some());
        l.borrow_mut().keymaps += 1;
    }));
    let l = log.clone();
    listeners.push(
        server
            .events
            .destroy
            .listen(move |_| l.borrow_mut().destroys += 1),
    );
    Vk {
        _manager: manager,
        vk,
        server,
        log,
        _listeners: listeners,
    }
}

fn send_keymap(vk: &CcZwpVirtualKeyboardV1, text: &str) {
    let (fd, len) = keymap_fd(text);
    vk.send_keymap(1, fd.as_fd(), len); // WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1
}

#[test]
fn virtual_keyboard_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("zwp_virtual_keyboard_manager_v1"),
        Some(1)
    );
}

#[test]
fn virtual_keyboard_key_before_a_keymap_is_an_error() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    vk.vk.send_key(10, 2, 1);
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, vk.vk.proxy().expect("vk").id());
    assert_eq!(code, 0); // ZWP_VIRTUAL_KEYBOARD_V1_ERROR_NO_KEYMAP
    assert_eq!(message, "Key event received before a keymap was set");
    assert!(vk.log.borrow().keys.is_empty());
}

#[test]
fn virtual_keyboard_modifiers_before_a_keymap_is_an_error() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    vk.vk.send_modifiers(1, 0, 0, 0);
    let (_, code, message) = env.expect_error(&client);
    assert_eq!(code, 0);
    assert_eq!(message, "Mods event received before a keymap was set");
    assert!(vk.log.borrow().mods.is_empty());
}

#[test]
fn virtual_keyboard_keymap_keys_and_modifiers() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    send_keymap(&vk.vk, KEYMAP);
    env.roundtrip(&client);
    assert_eq!(vk.log.borrow().keymaps, 1);

    vk.vk.send_key(100, 2, 1);
    vk.vk.send_modifiers(1, 2, 4, 1);
    vk.vk.send_key(101, 2, 0);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    let log = vk.log.borrow();
    assert_eq!(log.keys.len(), 2);
    assert_eq!(log.keys[0].time_ms, 100);
    assert_eq!(log.keys[0].keycode, 2);
    assert_eq!(log.keys[0].state.0, 1);
    assert_eq!(log.keys[1].time_ms, 101);
    assert_eq!(log.keys[1].state.0, 0);
    assert_eq!(
        log.mods,
        vec![KeyboardModifiersEvent {
            depressed: 1,
            latched: 2,
            locked: 4,
            group: 1
        }]
    );
}

#[test]
fn virtual_keyboard_invalid_keymap_is_out_of_memory() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    send_keymap(&vk.vk, "this is not a keymap");
    let (object, code, _) = env.expect_error(&client);
    // wl_resource_post_no_memory: wl_display's WL_DISPLAY_ERROR_NO_MEMORY
    assert_eq!(object, 1);
    assert_eq!(code, 2);
    assert_eq!(vk.log.borrow().keymaps, 0);
}

#[test]
fn virtual_keyboard_is_named_after_its_process() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    // misc:name_vk_after_proc defaults to true: the client is this test
    // process, named input_protocols_keyboard-<hash>
    let name = vk.server.name.get();
    assert!(
        name.starts_with("hyperwm-virtual-keyboard-input_protocols_keyboard"),
        "{name}"
    );
    assert!(vk.server.good());
    assert!(vk.server.client().is_some());
}

#[test]
fn virtual_keyboard_without_name_vk_after_proc_keeps_the_plain_name() {
    let env = Env::new();
    set_bool_option("misc:name_vk_after_proc", false);
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    assert_eq!(vk.server.name.get(), "hyperwm-virtual-keyboard");
}

#[test]
fn virtual_keyboard_destroy_keeps_pressed_keys_by_default() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    send_keymap(&vk.vk, KEYMAP);
    vk.vk.send_key(1, 2, 1);
    env.roundtrip(&client);
    let id = vk.vk.proxy().expect("vk").id();
    let weak = vk.server.downgrade();
    let Vk {
        vk: proxy,
        server,
        log,
        _listeners,
        _manager,
    } = vk;
    drop(server);
    proxy.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(weak.expired());
    let log = log.borrow();
    // input:virtualkeyboard:release_pressed_on_close defaults to false
    assert_eq!(log.keys.len(), 1);
    // destroy() emits destroy, then the destructor emits it again
    assert_eq!(log.destroys, 2);
    drop(_listeners);
}

#[test]
fn virtual_keyboard_destroy_releases_pressed_keys_when_configured() {
    let env = Env::new();
    set_bool_option("input:virtualkeyboard:release_pressed_on_close", true);
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    send_keymap(&vk.vk, KEYMAP);
    vk.vk.send_key(1, 2, 1);
    vk.vk.send_key(2, 3, 1);
    vk.vk.send_key(3, 3, 1); // already pressed: tracked once
    vk.vk.send_key(4, 2, 0); // released: no longer tracked
    env.roundtrip(&client);
    assert_eq!(vk.log.borrow().keys.len(), 4);

    vk.vk.send_destroy();
    env.roundtrip(&client);
    let log = vk.log.borrow();
    assert_eq!(log.keys.len(), 5);
    let release = log.keys[4];
    assert_eq!(release.keycode, 3);
    assert_eq!(release.state.0, 0);
    assert_eq!(log.destroys, 1); // the server object lives on in `vk.server`
}

#[test]
fn virtual_keyboard_disconnect_destroys_it() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    let weak = vk.server.downgrade();
    let log = vk.log.clone();
    let listeners = vk._listeners;
    drop((vk.vk, vk.server, vk._manager));
    drop(client);
    env.display.flush_clients();
    hyperwm_test_client::harness::dispatch_server(&env.display);
    assert!(weak.expired());
    assert_eq!(log.borrow().destroys, 2);
    drop(listeners);
}

#[test]
fn virtual_keyboard_device_follows_the_resource() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    let device = VirtualKeyboard::create(vk.server.clone());
    assert!(device.is_virtual());
    send_keymap(&vk.vk, KEYMAP);
    vk.vk.send_modifiers(1, 0, 0, 0);
    env.roundtrip(&client);
    assert_eq!(device.keyboard_base().modifiers_state.get().depressed, 1);
}

// ---------------------------------------------------------------------------
// keyboard shortcuts inhibit
// ---------------------------------------------------------------------------

fn shortcuts_manager(client: &Client) -> Sp<CcZwpKeyboardShortcutsInhibitManagerV1> {
    CcZwpKeyboardShortcutsInhibitManagerV1::new(client.bind(
        &client::keyboard_shortcuts_inhibit_unstable_v1::ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_INTERFACE,
        1,
    ))
}

#[test]
fn shortcuts_inhibit_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("zwp_keyboard_shortcuts_inhibit_manager_v1"),
        Some(1)
    );
}

#[test]
fn shortcuts_inhibit_is_always_active_and_inhibits_the_focused_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let surf = create_surface(&env, &client, &compositor);
    let other = create_surface(&env, &client, &compositor);
    let manager = shortcuts_manager(&client);
    let actives = counter();
    let inhibitor = CcZwpKeyboardShortcutsInhibitorV1::new(
        manager
            .send_inhibit_shortcuts(&surf.surface, &seat)
            .expect("inhibit_shortcuts"),
    );
    let a = actives.clone();
    inhibitor.set_active(move |_| a.set(a.get() + 1));
    env.roundtrip(&client);
    // "let's make the app believe it's always active"
    assert_eq!(actives.get(), 1);

    let proto = PROTO_SHORTCUTS_INHIBIT.pin();
    // nothing focused
    assert!(!proto.is_inhibited());
    focus_state().raw_surface_focus(other.server.clone(), Sp::null());
    assert!(!proto.is_inhibited());
    focus_state().raw_surface_focus(surf.server.clone(), Sp::null());
    assert!(proto.is_inhibited());

    // destroying the inhibitor lifts it
    let id = inhibitor.proxy().expect("inhibitor").id();
    inhibitor.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(!proto.is_inhibited());

    // and the surface can be inhibited again
    let again = CcZwpKeyboardShortcutsInhibitorV1::new(
        manager
            .send_inhibit_shortcuts(&surf.surface, &seat)
            .expect("inhibit again"),
    );
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    assert!(proto.is_inhibited());
    drop(again);
}

#[test]
fn shortcuts_inhibit_twice_for_a_surface_is_an_error() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let surf = create_surface(&env, &client, &compositor);
    let manager = shortcuts_manager(&client);
    let first = manager.send_inhibit_shortcuts(&surf.surface, &seat);
    let second = manager.send_inhibit_shortcuts(&surf.surface, &seat);
    let (object, code, message) = env.expect_error(&client);
    assert_eq!(object, manager.proxy().expect("manager").id());
    assert_eq!(code, 0); // ZWP_KEYBOARD_SHORTCUTS_INHIBIT_MANAGER_V1_ERROR_ALREADY_INHIBITED
    assert_eq!(message, "Already inhibited for surface resource");
    drop((first, second));
}

#[test]
fn shortcuts_inhibit_manager_destroy_keeps_the_inhibitor() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let surf = create_surface(&env, &client, &compositor);
    let manager = shortcuts_manager(&client);
    let inhibitor = manager.send_inhibit_shortcuts(&surf.surface, &seat);
    let manager_id = manager.proxy().expect("manager").id();
    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(manager_id).is_none());
    focus_state().raw_surface_focus(surf.server.clone(), Sp::null());
    assert!(PROTO_SHORTCUTS_INHIBIT.pin().is_inhibited());
    drop(inhibitor);
}

// ---------------------------------------------------------------------------
// text-input-v3
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Tiv3Events {
    enable: u32,
    disable: u32,
    reset: u32,
    commit: u32,
    destroy: u32,
}

#[derive(Default)]
struct Tiv3ClientLog {
    enter: Vec<u32>,
    leave: Vec<u32>,
    preedit: Vec<(Option<String>, i32, i32)>,
    commit: Vec<Option<String>>,
    delete: Vec<(u32, u32)>,
    done: Vec<u32>,
}

struct Tiv3 {
    _manager: Sp<CcZwpTextInputManagerV3>,
    ti: Sp<CcZwpTextInputV3>,
    server: Sp<TextInputV3>,
    events: Rc<RefCell<Tiv3Events>>,
    client_log: Rc<RefCell<Tiv3ClientLog>>,
    _listeners: Vec<ListenerHandle>,
}

fn text_input_v3(env: &Env, client: &Client) -> Tiv3 {
    let seat = client.seat();
    let created: Rc<RefCell<Option<Wp<TextInputV3>>>> = Rc::new(RefCell::new(None));
    let c = created.clone();
    let _new = PROTO_TEXT_INPUT_V3
        .pin()
        .events
        .new_text_input
        .listen(move |t| *c.borrow_mut() = Some(t.clone()));
    let manager = CcZwpTextInputManagerV3::new(client.bind(
        &client::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
        1,
    ));
    let ti = CcZwpTextInputV3::new(manager.send_get_text_input(&seat).expect("get_text_input"));
    let client_log = Rc::new(RefCell::new(Tiv3ClientLog::default()));
    let l = client_log.clone();
    ti.set_enter(move |_, s| l.borrow_mut().enter.push(s.map(|p| p.id()).unwrap_or(0)));
    let l = client_log.clone();
    ti.set_leave(move |_, s| l.borrow_mut().leave.push(s.map(|p| p.id()).unwrap_or(0)));
    let l = client_log.clone();
    ti.set_preedit_string(move |_, t, b, e| {
        l.borrow_mut().preedit.push((t.map(str::to_owned), b, e))
    });
    let l = client_log.clone();
    ti.set_commit_string(move |_, t| l.borrow_mut().commit.push(t.map(str::to_owned)));
    let l = client_log.clone();
    ti.set_delete_surrounding_text(move |_, b, a| l.borrow_mut().delete.push((b, a)));
    let l = client_log.clone();
    ti.set_done(move |_, s| l.borrow_mut().done.push(s));
    env.roundtrip(client);
    let server = created
        .borrow()
        .clone()
        .expect("new_text_input emitted")
        .lock();
    assert!(server.valid());
    let events = Rc::new(RefCell::new(Tiv3Events::default()));
    let mut listeners = Vec::new();
    let e = events.clone();
    listeners.push(
        server
            .events
            .enable
            .listen(move |_| e.borrow_mut().enable += 1),
    );
    let e = events.clone();
    listeners.push(
        server
            .events
            .disable
            .listen(move |_| e.borrow_mut().disable += 1),
    );
    let e = events.clone();
    listeners.push(
        server
            .events
            .reset
            .listen(move |_| e.borrow_mut().reset += 1),
    );
    let e = events.clone();
    listeners.push(
        server
            .events
            .on_commit
            .listen(move |_| e.borrow_mut().commit += 1),
    );
    let e = events.clone();
    listeners.push(
        server
            .events
            .destroy
            .listen(move |_| e.borrow_mut().destroy += 1),
    );
    Tiv3 {
        _manager: manager,
        ti,
        server,
        events,
        client_log,
        _listeners: listeners,
    }
}

#[test]
fn text_input_v3_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("zwp_text_input_manager_v3"), Some(1));
}

#[test]
fn text_input_v3_state_is_double_buffered() {
    let env = Env::new();
    let client = env.connect();
    let t = text_input_v3(&env, &client);
    t.ti.send_enable();
    t.ti.send_set_surrounding_text("hello", 2, 1);
    t.ti.send_set_text_change_cause(ZwpTextInputV3ChangeCause::OTHER);
    t.ti.send_set_content_type(
        ZwpTextInputV3ContentHint::SPELLCHECK,
        ZwpTextInputV3ContentPurpose::EMAIL,
    );
    t.ti.send_set_cursor_rectangle(1, 2, 3, 4);
    env.roundtrip(&client);

    // pending, not current
    {
        let pending = t.server.pending.borrow();
        assert!(pending.enabled.value);
        assert!(pending.enabled.is_enable_pending);
        assert!(pending.surrounding.updated);
        assert_eq!(pending.surrounding.text, "hello");
        assert_eq!(pending.surrounding.cursor, 2);
        assert_eq!(pending.surrounding.anchor, 1);
        assert_eq!(pending.cause.0, 1);
        assert!(pending.content_type.updated);
        assert_eq!(pending.content_type.hint.0, 2);
        assert_eq!(pending.content_type.purpose.0, 6);
        assert!(pending.box_.updated);
        assert_eq!(pending.box_.cursor_box, CBox::new(1.0, 2.0, 3.0, 4.0));
        assert!(!t.server.current.borrow().enabled.value);
    }
    assert_eq!(t.events.borrow().enable, 0);

    t.ti.send_commit();
    env.roundtrip(&client);
    {
        let current = t.server.current.borrow();
        assert!(current.enabled.value);
        assert_eq!(current.surrounding.text, "hello");
        assert_eq!(current.box_.cursor_box, CBox::new(1.0, 2.0, 3.0, 4.0));
        // the enable and disable flags are cleared on the pending state only
        assert!(current.enabled.is_enable_pending);
        let pending = t.server.pending.borrow();
        assert!(!pending.enabled.is_enable_pending);
        assert!(!pending.enabled.is_disable_pending);
    }
    assert_eq!(t.events.borrow().enable, 1);
    assert_eq!(t.events.borrow().commit, 0);

    // a commit without enable or disable is a plain state update
    t.ti.send_set_surrounding_text("hello world", 11, 11);
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().commit, 1);
    assert_eq!(t.server.current.borrow().surrounding.text, "hello world");

    // disable
    t.ti.send_disable();
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().disable, 1);
    assert!(!t.server.current.borrow().enabled.value);

    // a commit on a disabled text input is a state update too
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().commit, 2);
}

#[test]
fn text_input_v3_enable_resets_the_pending_updates() {
    let env = Env::new();
    let client = env.connect();
    let t = text_input_v3(&env, &client);
    t.ti.send_set_surrounding_text("x", 0, 0);
    t.ti.send_set_content_type(
        ZwpTextInputV3ContentHint::LATIN,
        ZwpTextInputV3ContentPurpose::DIGITS,
    );
    t.ti.send_set_cursor_rectangle(5, 5, 1, 1);
    t.ti.send_set_text_change_cause(ZwpTextInputV3ChangeCause::OTHER);
    t.ti.send_enable();
    env.roundtrip(&client);
    let pending = t.server.pending.borrow();
    // State::reset clears the updated flags and the cause, not the values
    assert!(!pending.surrounding.updated);
    assert!(!pending.content_type.updated);
    assert!(!pending.box_.updated);
    assert_eq!(pending.cause.0, 0); // ZWP_TEXT_INPUT_V3_CHANGE_CAUSE_INPUT_METHOD
    assert_eq!(pending.surrounding.text, "x");
    assert!(pending.enabled.value);
}

#[test]
fn text_input_v3_enable_on_an_enabled_text_input_is_a_reset() {
    // Any enable on an enabled text input deactivates and activates the
    // input method again, i.e. the commit emits reset.
    let env = Env::new();
    let client = env.connect();
    let t = text_input_v3(&env, &client);
    t.ti.send_enable();
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().enable, 1);

    // a lone enable
    t.ti.send_enable();
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().reset, 1);
    assert_eq!(t.events.borrow().commit, 0);

    // a disable and an enable in one commit (a reset already)
    t.ti.send_disable();
    t.ti.send_enable();
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().reset, 2);
    assert_eq!(t.events.borrow().disable, 0);

    // the next commit without enable is a plain update again
    t.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(t.events.borrow().reset, 2);
    assert_eq!(t.events.borrow().commit, 1);
}

#[test]
fn text_input_v3_events_reach_the_client() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let t = text_input_v3(&env, &client);
    let surface_id = surf.surface.proxy().expect("surface").id();

    t.server.enter(surf.server.clone());
    t.server.preedit_string("pre", 1, 2);
    t.server.commit_string("commit");
    t.server.delete_surrounding_text(3, 4);
    t.server.send_done();
    t.server.leave(surf.server.clone());
    env.roundtrip(&client);
    {
        let log = t.client_log.borrow();
        assert_eq!(log.enter, vec![surface_id]);
        assert_eq!(log.leave, vec![surface_id]);
        assert_eq!(log.preedit, vec![(Some("pre".to_owned()), 1, 2)]);
        assert_eq!(log.commit, vec![Some("commit".to_owned())]);
        assert_eq!(log.delete, vec![(3, 4)]);
        // no commit yet: serial 0
        assert_eq!(log.done, vec![0]);
    }

    // the serial counts the commits
    t.ti.send_commit();
    t.ti.send_commit();
    env.roundtrip(&client);
    t.server.send_done();
    env.roundtrip(&client);
    assert_eq!(t.client_log.borrow().done, vec![0, 2]);
    assert!(t.server.good());
    assert!(t.server.client().is_some());
}

#[test]
fn text_input_v3_destroy_frees_it() {
    let env = Env::new();
    let client = env.connect();
    let t = text_input_v3(&env, &client);
    let id = t.ti.proxy().expect("ti").id();
    let weak = t.server.downgrade();
    let events = t.events.clone();
    let listeners = t._listeners;
    drop(t.server);
    t.ti.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(weak.expired());
    assert_eq!(events.borrow().destroy, 1);
    drop(listeners);
}

#[test]
fn text_input_v3_manager_destroy() {
    let env = Env::new();
    let client = env.connect();
    let t = text_input_v3(&env, &client);
    let id = t._manager.proxy().expect("manager").id();
    t._manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    // the text input stays
    assert!(t.server.good());
}

// ---------------------------------------------------------------------------
// text-input-v1 (its requests are tested in src/protocols/text_input_v1.rs,
// where the text input's private members are visible)
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Tiv1ClientLog {
    enter: Vec<u32>,
    leave: u32,
    preedit_cursor: Vec<i32>,
    preedit_styling: Vec<(u32, u32, u32)>,
    preedit_string: Vec<(u32, String, String)>,
    commit_string: Vec<(u32, String)>,
    delete: Vec<(i32, u32)>,
}

#[test]
fn text_input_v1_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(client.global_version("zwp_text_input_manager_v1"), Some(1));
}

#[test]
fn text_input_v1_events_reach_the_client() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let surf = create_surface(&env, &client, &compositor);
    let created: Rc<RefCell<Option<Wp<TextInputV1>>>> = Rc::new(RefCell::new(None));
    let c = created.clone();
    let _new = PROTO_TEXT_INPUT_V1
        .pin()
        .events
        .new_text_input
        .listen(move |t| *c.borrow_mut() = Some(t.clone()));
    let manager = CcZwpTextInputManagerV1::new(client.bind(
        &client::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
        1,
    ));
    let ti = CcZwpTextInputV1::new(manager.send_create_text_input().expect("create_text_input"));
    let log = Rc::new(RefCell::new(Tiv1ClientLog::default()));
    let l = log.clone();
    ti.set_enter(move |_, s| l.borrow_mut().enter.push(s.map(|p| p.id()).unwrap_or(0)));
    let l = log.clone();
    ti.set_leave(move |_| l.borrow_mut().leave += 1);
    let l = log.clone();
    ti.set_preedit_cursor(move |_, i| l.borrow_mut().preedit_cursor.push(i));
    let l = log.clone();
    ti.set_preedit_styling(move |_, i, n, s| l.borrow_mut().preedit_styling.push((i, n, s.0)));
    let l = log.clone();
    ti.set_preedit_string(move |_, s, t, c| {
        l.borrow_mut()
            .preedit_string
            .push((s, t.to_owned(), c.to_owned()))
    });
    let l = log.clone();
    ti.set_commit_string(move |_, s, t| l.borrow_mut().commit_string.push((s, t.to_owned())));
    let l = log.clone();
    ti.set_delete_surrounding_text(move |_, i, n| l.borrow_mut().delete.push((i, n)));
    env.roundtrip(&client);
    let server = created.borrow().clone().expect("new_text_input").lock();
    assert!(server.valid());
    assert!(server.good());
    assert!(server.client().is_some());

    let surface_id = surf.surface.proxy().expect("surface").id();
    server.enter(surf.server.clone());
    server.preedit_cursor(3);
    server.preedit_styling(
        1,
        2,
        server::text_input_unstable_v1::ZwpTextInputV1PreeditStyle::UNDERLINE,
    );
    server.preedit_string(7, "text", "commit");
    server.commit_string(8, "done");
    server.delete_surrounding_text(-1, 2);
    server.leave();
    env.roundtrip(&client);
    let log = log.borrow();
    assert_eq!(log.enter, vec![surface_id]);
    assert_eq!(log.leave, 1);
    assert_eq!(log.preedit_cursor, vec![3]);
    assert_eq!(
        log.preedit_styling,
        vec![(1, 2, ZwpTextInputV1PreeditStyle::UNDERLINE.0)]
    );
    assert_eq!(
        log.preedit_string,
        vec![(7, "text".to_owned(), "commit".to_owned())]
    );
    assert_eq!(log.commit_string, vec![(8, "done".to_owned())]);
    assert_eq!(log.delete, vec![(-1, 2)]);
}

#[test]
fn text_input_v1_disconnect_frees_it() {
    let env = Env::new();
    let client = env.connect();
    let created: Rc<RefCell<Option<Wp<TextInputV1>>>> = Rc::new(RefCell::new(None));
    let c = created.clone();
    let _new = PROTO_TEXT_INPUT_V1
        .pin()
        .events
        .new_text_input
        .listen(move |t| *c.borrow_mut() = Some(t.clone()));
    let manager = CcZwpTextInputManagerV1::new(client.bind(
        &client::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
        1,
    ));
    let ti = manager.send_create_text_input();
    env.roundtrip(&client);
    let weak = created.borrow().clone().expect("new_text_input");
    assert!(!weak.expired());
    drop((ti, manager, client));
    hyperwm_test_client::harness::dispatch_server(&env.display);
    assert!(weak.expired());
}

// ---------------------------------------------------------------------------
// input-method-v2
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ImeClientLog {
    activate: u32,
    deactivate: u32,
    surrounding: Vec<(String, u32, u32)>,
    cause: Vec<u32>,
    content: Vec<(u32, u32)>,
    done: u32,
    unavailable: u32,
}

struct Ime {
    manager: Sp<CcZwpInputMethodManagerV2>,
    ime: Sp<CcZwpInputMethodV2>,
    server: Sp<InputMethodV2>,
    log: Rc<RefCell<ImeClientLog>>,
}

fn input_method(env: &Env, client: &Client) -> Ime {
    let seat = client.seat();
    let created: Rc<RefCell<Option<Sp<InputMethodV2>>>> = Rc::new(RefCell::new(None));
    let c = created.clone();
    let _new = PROTO_IME
        .pin()
        .events
        .new_ime
        .listen(move |i| *c.borrow_mut() = Some(i.clone()));
    let manager = CcZwpInputMethodManagerV2::new(client.bind(
        &client::input_method_unstable_v2::ZWP_INPUT_METHOD_MANAGER_V2_INTERFACE,
        1,
    ));
    let ime = CcZwpInputMethodV2::new(
        manager
            .send_get_input_method(&seat)
            .expect("get_input_method"),
    );
    let log = Rc::new(RefCell::new(ImeClientLog::default()));
    let l = log.clone();
    ime.set_activate(move |_| l.borrow_mut().activate += 1);
    let l = log.clone();
    ime.set_deactivate(move |_| l.borrow_mut().deactivate += 1);
    let l = log.clone();
    ime.set_surrounding_text(move |_, t, c, a| {
        l.borrow_mut().surrounding.push((t.to_owned(), c, a))
    });
    let l = log.clone();
    ime.set_text_change_cause(move |_, c| l.borrow_mut().cause.push(c.0));
    let l = log.clone();
    ime.set_content_type(move |_, h, p| l.borrow_mut().content.push((h.0, p.0)));
    let l = log.clone();
    ime.set_done(move |_| l.borrow_mut().done += 1);
    let l = log.clone();
    ime.set_unavailable(move |_| l.borrow_mut().unavailable += 1);
    env.roundtrip(client);
    let server = created.borrow().clone().expect("new_ime emitted");
    Ime {
        manager,
        ime,
        server,
        log,
    }
}

#[test]
fn input_method_global_version() {
    let env = Env::new();
    let client = env.connect();
    assert_eq!(
        client.global_version("zwp_input_method_manager_v2"),
        Some(1)
    );
}

#[test]
fn input_method_events_reach_the_client() {
    let env = Env::new();
    let client = env.connect();
    let ime = input_method(&env, &client);
    assert!(ime.server.good());
    assert!(ime.server.client().is_some());

    ime.server.activate();
    ime.server.activate(); // already active: nothing
    ime.server.surrounding_text("abc", 1, 2);
    ime.server
        .text_change_cause(server::text_input_unstable_v3::ZwpTextInputV3ChangeCause::OTHER);
    ime.server.text_content_type(
        server::text_input_unstable_v3::ZwpTextInputV3ContentHint::MULTILINE,
        server::text_input_unstable_v3::ZwpTextInputV3ContentPurpose::URL,
    );
    ime.server.done();
    ime.server.deactivate();
    ime.server.deactivate(); // already inactive: nothing
    ime.server.unavailable();
    env.roundtrip(&client);
    let log = ime.log.borrow();
    assert_eq!(log.activate, 1);
    assert_eq!(log.deactivate, 1);
    assert_eq!(log.surrounding, vec![("abc".to_owned(), 1, 2)]);
    assert_eq!(log.cause, vec![1]);
    assert_eq!(log.content, vec![(512, 5)]);
    assert_eq!(log.done, 1);
    assert_eq!(log.unavailable, 1);
}

#[test]
fn input_method_state_is_double_buffered() {
    let env = Env::new();
    let client = env.connect();
    let ime = input_method(&env, &client);
    let commits = counter();
    let c = commits.clone();
    let _l = ime
        .server
        .events
        .on_commit
        .listen(move |_| c.set(c.get() + 1));

    ime.ime.send_commit_string("text");
    ime.ime.send_delete_surrounding_text(1, 2);
    ime.ime.send_set_preedit_string("pre", 0, 3);
    env.roundtrip(&client);
    {
        let pending = ime.server.pending.borrow();
        assert!(pending.committed_string.committed);
        assert_eq!(pending.committed_string.string, "text");
        assert!(pending.delete_surrounding.committed);
        assert_eq!(
            (
                pending.delete_surrounding.before,
                pending.delete_surrounding.after
            ),
            (1, 2)
        );
        assert!(pending.preedit_string.committed);
        assert_eq!(pending.preedit_string.string, "pre");
        assert_eq!(
            (pending.preedit_string.begin, pending.preedit_string.end),
            (0, 3)
        );
        assert!(!ime.server.current.borrow().committed_string.committed);
    }
    assert_eq!(commits.get(), 0);

    ime.ime.send_commit(1);
    env.roundtrip(&client);
    assert_eq!(commits.get(), 1);
    {
        let current = ime.server.current.borrow();
        assert!(current.committed_string.committed);
        assert_eq!(current.committed_string.string, "text");
        assert!(current.delete_surrounding.committed);
        assert!(current.preedit_string.committed);
        // State::reset clears the committed flags, not the values
        let pending = ime.server.pending.borrow();
        assert!(!pending.committed_string.committed);
        assert!(!pending.delete_surrounding.committed);
        assert!(!pending.preedit_string.committed);
        assert_eq!(pending.committed_string.string, "text");
    }

    // an empty commit carries nothing
    ime.ime.send_commit(2);
    env.roundtrip(&client);
    assert_eq!(commits.get(), 2);
    assert!(!ime.server.current.borrow().committed_string.committed);
}

#[test]
fn input_method_a_second_one_is_unavailable_through_the_relay() {
    let env = Env::new();
    let client = env.connect();
    let first = input_method(&env, &client);
    let second = input_method(&env, &client);
    assert_eq!(first.log.borrow().unavailable, 0);
    assert_eq!(second.log.borrow().unavailable, 1);
}

#[test]
fn input_method_destroy_emits_destroy_twice_and_frees_it() {
    let env = Env::new();
    let client = env.connect();
    let ime = input_method(&env, &client);
    let destroys = counter();
    let d = destroys.clone();
    let _l = ime
        .server
        .events
        .destroy
        .listen(move |_| d.set(d.get() + 1));
    let id = ime.ime.proxy().expect("ime").id();
    let weak = ime.server.downgrade();
    let Ime {
        ime: proxy,
        server,
        manager,
        ..
    } = ime;
    drop(server);
    proxy.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(weak.expired());
    // the destroy handler emits it, then the destructor
    assert_eq!(destroys.get(), 2);

    let manager_id = manager.proxy().expect("manager").id();
    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(manager_id).is_none());
}

/// The text input rectangles a popup client received (x, y, w, h).
type Rectangles = Rc<RefCell<Vec<(i32, i32, i32, i32)>>>;

struct Popup {
    popup: Sp<CcZwpInputPopupSurfaceV2>,
    server: Sp<InputMethodPopupV2>,
    surf: Surf,
    rectangles: Rectangles,
    /// Whether the surface's next commits carry a texture.
    with_texture: Rc<Cell<bool>>,
    _texture: ListenerHandle,
}

fn popup(env: &Env, client: &Client, compositor: &CcWlCompositor, ime: &Ime) -> Popup {
    let surf = create_surface(env, client, compositor);
    // a texture on the committed state, ahead of the popup's own listener
    let with_texture = Rc::new(Cell::new(false));
    let w = surf.server.downgrade();
    let wt = with_texture.clone();
    let texture = surf.server.events.commit.listen(move |_| {
        let s = w.pin();
        s.current.borrow_mut().texture = if wt.get() { fake_texture() } else { Sp::null() };
    });
    let created: Rc<RefCell<Option<Sp<InputMethodPopupV2>>>> = Rc::new(RefCell::new(None));
    let c = created.clone();
    let _new = ime
        .server
        .events
        .new_popup
        .listen(move |p| *c.borrow_mut() = Some(p.clone()));
    let popup = CcZwpInputPopupSurfaceV2::new(
        ime.ime
            .send_get_input_popup_surface(&surf.surface)
            .expect("get_input_popup_surface"),
    );
    let rectangles = Rc::new(RefCell::new(Vec::new()));
    let r = rectangles.clone();
    popup.set_text_input_rectangle(move |_, x, y, w, h| r.borrow_mut().push((x, y, w, h)));
    env.roundtrip(client);
    let server = created.borrow().clone().expect("new_popup emitted");
    Popup {
        popup,
        server,
        surf,
        rectangles,
        with_texture,
        _texture: texture,
    }
}

fn damage_commit(env: &Env, client: &Client, surf: &Surf) {
    surf.surface.send_damage(0, 0, 1, 1);
    surf.surface.send_commit();
    env.roundtrip(client);
}

#[test]
fn input_method_popup_maps_with_a_buffer_and_gets_the_input_rectangle() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let ime = input_method(&env, &client);
    let p = popup(&env, &client, &compositor, &ime);
    assert!(p.server.good());
    assert!(p.server.surface() == p.surf.server);
    assert!(!p.server.mapped.get());

    let maps = counter();
    let unmaps = counter();
    let commits = counter();
    let (m, u, c) = (maps.clone(), unmaps.clone(), commits.clone());
    let _lm = p.server.events.map.listen(move |_| m.set(m.get() + 1));
    let _lu = p.server.events.unmap.listen(move |_| u.set(u.get() + 1));
    let _lc = p.server.events.commit.listen(move |_| c.set(c.get() + 1));

    // the input method's rectangle reaches every popup
    ime.server
        .send_input_rectangle(CBox::new(1.0, 2.0, 30.0, 40.0));
    env.roundtrip(&client);
    assert_eq!(*p.rectangles.borrow(), vec![(1, 2, 30, 40)]);

    // a commit without a texture is a commit of the unmapped popup
    damage_commit(&env, &client, &p.surf);
    assert_eq!((maps.get(), unmaps.get(), commits.get()), (0, 0, 1));

    // a commit with a texture maps the popup and its surface
    p.with_texture.set(true);
    damage_commit(&env, &client, &p.surf);
    assert_eq!((maps.get(), unmaps.get(), commits.get()), (1, 0, 1));
    assert!(p.server.mapped.get());
    assert!(p.surf.server.mapped.get());

    // a further commit with a texture is a commit
    damage_commit(&env, &client, &p.surf);
    assert_eq!((maps.get(), unmaps.get(), commits.get()), (1, 0, 2));

    // a commit without a texture unmaps it
    p.with_texture.set(false);
    damage_commit(&env, &client, &p.surf);
    assert_eq!((maps.get(), unmaps.get(), commits.get()), (1, 1, 2));
    assert!(!p.server.mapped.get());
    assert!(!p.surf.server.mapped.get());
    drop(p.popup);
}

#[test]
fn input_method_popup_unmaps_when_its_surface_goes() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let ime = input_method(&env, &client);
    let p = popup(&env, &client, &compositor, &ime);
    p.with_texture.set(true);
    damage_commit(&env, &client, &p.surf);
    assert!(p.server.mapped.get());
    let unmaps = counter();
    let u = unmaps.clone();
    let _lu = p.server.events.unmap.listen(move |_| u.set(u.get() + 1));
    p.surf.surface.send_destroy();
    env.roundtrip(&client);
    assert_eq!(unmaps.get(), 1);
    assert!(!p.server.surface().valid());
}

#[test]
fn input_method_popup_destroy_and_surface_destroy() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let ime = input_method(&env, &client);
    let p = popup(&env, &client, &compositor, &ime);
    let destroys = counter();
    let d = destroys.clone();
    let _ld = p.server.events.destroy.listen(move |_| d.set(d.get() + 1));

    // the surface's destruction clears the popup's surface
    p.surf.surface.send_destroy();
    env.roundtrip(&client);
    assert!(!p.server.surface().valid());
    assert!(p.server.good());

    // the popup's destruction frees it
    let id = p.popup.proxy().expect("popup").id();
    let weak = p.server.downgrade();
    drop(p.server);
    p.popup.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(weak.expired());
    assert_eq!(destroys.get(), 1);

    // the input method's rectangle has no popup left to reach
    ime.server
        .send_input_rectangle(CBox::new(0.0, 0.0, 1.0, 1.0));
    env.roundtrip(&client);
    assert!(p.rectangles.borrow().is_empty());
}

#[derive(Default)]
struct GrabLog {
    keymaps: Vec<(u32, u32, Vec<u8>)>,
    keys: Vec<(u32, u32, u32, u32)>,
    mods: Vec<(u32, u32, u32, u32, u32)>,
    repeat: Vec<(i32, i32)>,
}

fn grab(ime: &Ime) -> (Sp<CcZwpInputMethodKeyboardGrabV2>, Rc<RefCell<GrabLog>>) {
    let grab =
        CcZwpInputMethodKeyboardGrabV2::new(ime.ime.send_grab_keyboard().expect("grab_keyboard"));
    let log = Rc::new(RefCell::new(GrabLog::default()));
    let l = log.clone();
    grab.set_keymap(move |_, format, fd, size| {
        let mut buf = vec![0u8; size as usize];
        let n = rustix::io::pread(&fd, &mut buf, 0).expect("pread keymap");
        buf.truncate(n);
        l.borrow_mut().keymaps.push((format.0, size, buf));
    });
    let l = log.clone();
    grab.set_key(move |_, serial, time, key, state| {
        l.borrow_mut().keys.push((serial, time, key, state.0))
    });
    let l = log.clone();
    grab.set_modifiers(move |_, serial, d, la, lo, g| {
        l.borrow_mut().mods.push((serial, d, la, lo, g))
    });
    let l = log.clone();
    grab.set_repeat_info(move |_, rate, delay| l.borrow_mut().repeat.push((rate, delay)));
    (grab, log)
}

#[test]
fn input_method_keyboard_grab_without_a_keyboard() {
    let env = Env::new();
    let client = env.connect();
    // the serials need the client's wl_seat
    let _seat = client.seat();
    let ime = input_method(&env, &client);
    assert!(!ime.server.has_grab());
    assert!(ime.server.grab_client().is_none());
    let (g, log) = grab(&ime);
    env.roundtrip(&client);
    // "IME called but no active keyboard???": no keymap is sent
    assert!(log.borrow().keymaps.is_empty());
    assert!(ime.server.has_grab());
    assert!(ime.server.grab_client().is_some());

    ime.server
        .send_key(5, 30, server::wayland::WlKeyboardKeyState::PRESSED);
    ime.server.send_mods(1, 2, 3, 0);
    env.roundtrip(&client);
    {
        let log = log.borrow();
        assert_eq!(log.keys.len(), 1);
        let (serial, time, key, state) = log.keys[0];
        assert_eq!((time, key, state), (5, 30, 1));
        assert_eq!(log.mods.len(), 1);
        assert_eq!(
            (log.mods[0].1, log.mods[0].2, log.mods[0].3, log.mods[0].4),
            (1, 2, 3, 0)
        );
        // each event takes the next serial
        assert!(serial > 0);
        assert!(log.mods[0].0 > serial);
    }

    // release drops the grab
    let id = g.proxy().expect("grab").id();
    g.send_release();
    env.roundtrip(&client);
    assert!(client.server_object(id).is_none());
    assert!(!ime.server.has_grab());
    assert!(ime.server.grab_client().is_none());
}

#[test]
fn input_method_keyboard_grab_sends_the_keyboard_data_once_per_keyboard() {
    let env = Env::new();
    let client = env.connect();
    let vk = virtual_keyboard(&env, &client);
    let keyboard = VirtualKeyboard::create(vk.server.clone());
    let kb = keyboard.keyboard_base();
    kb.xkb_keymap_v1_string.set(KEYMAP.to_owned());
    kb.repeat_rate.set(25);
    kb.repeat_delay.set(600);
    kb.modifiers_state.set(KeyboardModifiersState {
        depressed: 1,
        latched: 0,
        locked: 2,
        group: 0,
    });
    let dyn_keyboard: Sp<dyn IKeyboard> = upcast!(keyboard.clone(), dyn IKeyboard);
    G_SEAT_MANAGER.pin().keyboard.set(dyn_keyboard.downgrade());

    let ime = input_method(&env, &client);
    let (_g, log) = grab(&ime);
    env.roundtrip(&client);
    {
        let log = log.borrow();
        assert_eq!(log.keymaps.len(), 1);
        let (format, size, bytes) = &log.keymaps[0];
        assert_eq!(*format, 1); // WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1
        assert_eq!(*size as usize, KEYMAP.len() + 1);
        assert_eq!(&bytes[..KEYMAP.len()], KEYMAP.as_bytes());
        assert_eq!(bytes[KEYMAP.len()], 0);
        assert_eq!(log.mods.len(), 1);
        assert_eq!((log.mods[0].1, log.mods[0].3), (1, 2));
        assert_eq!(log.repeat, vec![(25, 600)]);
    }

    // the same keyboard again sends nothing
    ime.server.set_keyboard(dyn_keyboard.clone());
    env.roundtrip(&client);
    assert_eq!(log.borrow().keymaps.len(), 1);
    G_SEAT_MANAGER.pin().keyboard.set(Wp::default());
}
