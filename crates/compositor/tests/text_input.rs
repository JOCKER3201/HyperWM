// HyperWM tests of src/managers/input/text_input.rs, input_method_relay.rs and
// input_method_popup.rs, through in-process clients of text-input-v3,
// text-input-v1 and input-method-v2 over socketpairs: a text input enters the
// focused surface of its client, its enable activates the input method with its
// state, the input method's commit reaches the text input, a disable and a
// focus change deactivate it, a second input method is unavailable, popups are
// tracked, and a text-input-v3 enable on an enabled text input deactivates and
// activates the input method again with the text input's state. Expected
// values come from the implementations' rules and the protocol XMLs.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

mod protocols_input_support;

use protocols_input_support::*;

use hyperwm_test_client::client::input_method_unstable_v2::{
    CcZwpInputMethodManagerV2, CcZwpInputMethodV2, CcZwpInputPopupSurfaceV2,
};
use hyperwm_test_client::client::text_input_unstable_v1::{
    CcZwpTextInputManagerV1, CcZwpTextInputV1,
};
use hyperwm_test_client::client::text_input_unstable_v3::{
    CcZwpTextInputManagerV3, CcZwpTextInputV3, ZwpTextInputV3ContentHint,
    ZwpTextInputV3ContentPurpose,
};

/// What the input method client saw.
#[derive(Default)]
struct ImeLog {
    activate: Cell<u32>,
    deactivate: Cell<u32>,
    done: Cell<u32>,
    unavailable: Cell<u32>,
    surrounding: RefCell<Vec<(String, u32, u32)>>,
    content: RefCell<Vec<(u32, u32)>>,
}

/// What a text input client saw.
#[derive(Default)]
struct TiLog {
    enter: Cell<u32>,
    leave: Cell<u32>,
    done: Cell<u32>,
    commits: RefCell<Vec<String>>,
    preedits: RefCell<Vec<(String, i32, i32)>>,
}

struct Ime {
    _manager: Sp<CcZwpInputMethodManagerV2>,
    ime: Sp<CcZwpInputMethodV2>,
    log: Rc<ImeLog>,
}

fn ime(client: &Client, seat: &CcWlSeat) -> Ime {
    let manager = CcZwpInputMethodManagerV2::new(client.bind(
        &client::input_method_unstable_v2::ZWP_INPUT_METHOD_MANAGER_V2_INTERFACE,
        1,
    ));
    let ime = CcZwpInputMethodV2::new(
        manager
            .send_get_input_method(seat)
            .expect("get_input_method"),
    );
    let log = Rc::new(ImeLog::default());
    let l = log.clone();
    ime.set_activate(move |_| l.activate.set(l.activate.get() + 1));
    let l = log.clone();
    ime.set_deactivate(move |_| l.deactivate.set(l.deactivate.get() + 1));
    let l = log.clone();
    ime.set_done(move |_| l.done.set(l.done.get() + 1));
    let l = log.clone();
    ime.set_unavailable(move |_| l.unavailable.set(l.unavailable.get() + 1));
    let l = log.clone();
    ime.set_surrounding_text(move |_, text, cursor, anchor| {
        l.surrounding
            .borrow_mut()
            .push((text.to_string(), cursor, anchor));
    });
    let l = log.clone();
    ime.set_content_type(move |_, hint, purpose| l.content.borrow_mut().push((hint.0, purpose.0)));
    Ime {
        _manager: manager,
        ime,
        log,
    }
}

struct Tiv3 {
    _manager: Sp<CcZwpTextInputManagerV3>,
    ti: Sp<CcZwpTextInputV3>,
    log: Rc<TiLog>,
}

fn text_input_v3(client: &Client, seat: &CcWlSeat) -> Tiv3 {
    let manager = CcZwpTextInputManagerV3::new(client.bind(
        &client::text_input_unstable_v3::ZWP_TEXT_INPUT_MANAGER_V3_INTERFACE,
        1,
    ));
    let ti = CcZwpTextInputV3::new(manager.send_get_text_input(seat).expect("get_text_input"));
    let log = Rc::new(TiLog::default());
    let l = log.clone();
    ti.set_enter(move |_, _| l.enter.set(l.enter.get() + 1));
    let l = log.clone();
    ti.set_leave(move |_, _| l.leave.set(l.leave.get() + 1));
    let l = log.clone();
    ti.set_done(move |_, _| l.done.set(l.done.get() + 1));
    let l = log.clone();
    ti.set_commit_string(move |_, text| {
        l.commits
            .borrow_mut()
            .push(text.unwrap_or_default().to_string())
    });
    let l = log.clone();
    ti.set_preedit_string(move |_, text, b, e| {
        l.preedits
            .borrow_mut()
            .push((text.unwrap_or_default().to_string(), b, e));
    });
    Tiv3 {
        _manager: manager,
        ti,
        log,
    }
}

/// A mapped surface of `client` (mapped as far as the text input asks:
/// the surface's `mapped` flag).
fn mapped_surface(env: &Env, client: &Client, compositor: &CcWlCompositor) -> Surf {
    let s = create_surface(env, client, compositor);
    s.server.mapped.set(true);
    s
}

fn relay_text_inputs() -> usize {
    G_INPUT_MANAGER.pin().relay.text_inputs().len()
}

fn focus(surface: &Sp<WlSurfaceResource>) {
    focus_state().raw_surface_focus(surface.clone(), Sp::null());
}

#[test]
fn a_text_input_enters_the_focused_surface_and_activates_the_input_method() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let im = ime(&client, &seat);
    let tiv3 = text_input_v3(&client, &seat);
    env.roundtrip(&client);
    assert_eq!(relay_text_inputs(), 1);
    assert!(G_INPUT_MANAGER.pin().relay.input_method.get().valid());

    // the keyboard focus moves to the surface: the text input of its client enters it
    focus(&s.server);
    env.roundtrip(&client);
    assert_eq!(tiv3.log.enter.get(), 1);
    let relay_ti = G_INPUT_MANAGER.pin().relay.text_inputs()[0].clone();
    assert!(relay_ti.pin().focused_surface() == s.server);
    assert!(relay_ti.pin().is_v3());

    // enable with state: the input method is activated and gets it
    tiv3.ti.send_enable();
    tiv3.ti.send_set_surrounding_text("hello", 5, 2);
    tiv3.ti.send_set_content_type(
        ZwpTextInputV3ContentHint(0x2),
        ZwpTextInputV3ContentPurpose(0x8),
    );
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(im.log.activate.get(), 1);
    assert_eq!(im.log.deactivate.get(), 0);
    assert_eq!(
        *im.log.surrounding.borrow(),
        vec![("hello".to_string(), 5, 2)]
    );
    assert_eq!(*im.log.content.borrow(), vec![(0x2, 0x8)]);
    assert_eq!(im.log.done.get(), 1);
    assert!(G_INPUT_MANAGER.pin().relay.get_focused_text_input() == relay_ti);

    // a state update without enable: committed to the input method, no activation
    tiv3.ti.send_set_surrounding_text("hello world", 11, 11);
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(im.log.activate.get(), 1);
    assert_eq!(im.log.done.get(), 2);
    assert_eq!(im.log.surrounding.borrow().last().unwrap().0, "hello world");

    // the input method's commit reaches the text input
    im.ime.send_set_preedit_string("wo", 0, 2);
    im.ime.send_commit_string("hi");
    im.ime.send_commit(im.log.done.get());
    env.roundtrip(&client);
    assert_eq!(*tiv3.log.commits.borrow(), vec!["hi".to_string()]);
    assert_eq!(*tiv3.log.preedits.borrow(), vec![("wo".to_string(), 0, 2)]);
    assert_eq!(tiv3.log.done.get(), 1);

    // disable: deactivated
    tiv3.ti.send_disable();
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(im.log.deactivate.get(), 1);
}

#[test]
fn an_enable_on_an_enabled_text_input_resets_the_input_method() {
    // text-input-v3: an enable on an enabled text input resets the input method
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let im = ime(&client, &seat);
    let tiv3 = text_input_v3(&client, &seat);
    env.roundtrip(&client);
    focus(&s.server);
    tiv3.ti.send_enable();
    tiv3.ti.send_set_surrounding_text("field one", 3, 3);
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(
        (
            im.log.activate.get(),
            im.log.deactivate.get(),
            im.log.done.get()
        ),
        (1, 0, 1)
    );

    // the focus moved to another field of the same surface: a lone enable
    tiv3.ti.send_enable();
    tiv3.ti.send_set_surrounding_text("field two", 0, 0);
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    // deactivated and activated again with the text input's state, as a disable and an enable in one commit
    assert_eq!(im.log.deactivate.get(), 1);
    assert_eq!(im.log.activate.get(), 2);
    assert_eq!(im.log.done.get(), 2);
    assert_eq!(im.log.surrounding.borrow().last().unwrap().0, "field two");

    // a tap into the focused field asks again (GTK's activate_osk): the same reset
    tiv3.ti.send_enable();
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!((im.log.activate.get(), im.log.deactivate.get()), (3, 2));

    // a disable and an enable in one commit stay a reset too
    tiv3.ti.send_disable();
    tiv3.ti.send_enable();
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!((im.log.activate.get(), im.log.deactivate.get()), (4, 3));

    // a commit without an enable stays a state update: no reset, the state reaches the input method
    let done = im.log.done.get();
    tiv3.ti.send_set_surrounding_text("field three", 1, 1);
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!((im.log.activate.get(), im.log.deactivate.get()), (4, 3));
    assert_eq!(im.log.done.get(), done + 1);
    assert_eq!(im.log.surrounding.borrow().last().unwrap().0, "field three");
}

#[test]
fn a_focus_change_moves_the_text_input_and_deactivates_the_input_method() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let other = mapped_surface(&env, &client, &compositor);
    let im = ime(&client, &seat);
    let tiv3 = text_input_v3(&client, &seat);
    env.roundtrip(&client);
    focus(&s.server);
    tiv3.ti.send_enable();
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    let before = (im.log.activate.get(), im.log.deactivate.get());

    // the keyboard focus moves on: the text input leaves and enters the other surface
    focus(&other.server);
    env.roundtrip(&client);
    assert_eq!(tiv3.log.leave.get(), 1);
    assert_eq!(tiv3.log.enter.get(), 2);
    // leaving deactivated the input method
    assert_eq!(im.log.deactivate.get(), before.1 + 1);
}

#[test]
fn a_second_input_method_is_unavailable() {
    let env = Env::new();
    let client = env.connect();
    let seat = client.seat();
    let first = ime(&client, &seat);
    env.roundtrip(&client);
    let second = ime(&client, &seat);
    env.roundtrip(&client);
    assert_eq!(first.log.unavailable.get(), 0);
    assert_eq!(second.log.unavailable.get(), 1);
}

#[test]
fn an_input_method_registered_later_enters_the_focused_clients_text_inputs() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let tiv3 = text_input_v3(&client, &seat);
    env.roundtrip(&client);
    focus(&s.server);
    env.roundtrip(&client);
    // no input method: the relay ignores the focus
    assert_eq!(tiv3.log.enter.get(), 0);

    let _im = ime(&client, &seat);
    env.roundtrip(&client);
    assert_eq!(tiv3.log.enter.get(), 1);
}

#[test]
fn a_destroyed_text_input_leaves_the_relay() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let im = ime(&client, &seat);
    let tiv3 = text_input_v3(&client, &seat);
    env.roundtrip(&client);
    focus(&s.server);
    tiv3.ti.send_enable();
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    assert_eq!(relay_text_inputs(), 1);
    tiv3.ti.send_destroy();
    env.roundtrip(&client);
    assert_eq!(relay_text_inputs(), 0);
    // no focused text input is left: the input method is deactivated
    assert!(im.log.deactivate.get() >= 1);
}

#[test]
fn unmapping_the_focused_surface_disables_the_text_input() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let im = ime(&client, &seat);
    let tiv3 = text_input_v3(&client, &seat);
    env.roundtrip(&client);
    focus(&s.server);
    tiv3.ti.send_enable();
    tiv3.ti.send_commit();
    env.roundtrip(&client);
    let ti = G_INPUT_MANAGER.pin().relay.text_inputs()[0].clone();
    assert!(ti.pin().is_enabled());

    s.server.events.unmap.emit(());
    assert!(!ti.pin().focused_surface().valid());
    assert!(
        !ti.pin().is_enabled(),
        "the v3 input's enabled state is dropped"
    );
    env.roundtrip(&client);
    assert_eq!(im.log.deactivate.get(), 1);
}

#[test]
fn a_v1_text_input_activates_on_the_focused_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let s = mapped_surface(&env, &client, &compositor);
    let im = ime(&client, &seat);
    let manager = CcZwpTextInputManagerV1::new(client.bind(
        &client::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
        1,
    ));
    let ti = CcZwpTextInputV1::new(manager.send_create_text_input().expect("create_text_input"));
    let entered = counter();
    let e = entered.clone();
    ti.set_enter(move |_, _| e.set(e.get() + 1));
    let commits = Rc::new(RefCell::new(Vec::<String>::new()));
    let c = commits.clone();
    ti.set_commit_string(move |_, _, text| c.borrow_mut().push(text.to_string()));
    env.roundtrip(&client);
    assert_eq!(relay_text_inputs(), 1);
    assert!(!G_INPUT_MANAGER.pin().relay.text_inputs()[0].pin().is_v3());

    focus(&s.server);
    ti.send_activate(&seat, &s.surface);
    env.roundtrip(&client);
    assert_eq!(entered.get(), 1, "v1 enters the surface it activates on");
    assert_eq!(im.log.activate.get(), 1);

    im.ime.send_commit_string("v1 text");
    im.ime.send_commit(1);
    env.roundtrip(&client);
    assert_eq!(*commits.borrow(), vec!["v1 text".to_string()]);

    ti.send_deactivate(&seat);
    env.roundtrip(&client);
    assert_eq!(im.log.deactivate.get(), 1);
}

#[test]
fn input_method_popups_are_tracked_by_surface() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let seat = client.seat();
    let im = ime(&client, &seat);
    let p = create_surface(&env, &client, &compositor);
    let popup = CcZwpInputPopupSurfaceV2::new(
        im.ime
            .send_get_input_popup_surface(&p.surface)
            .expect("popup"),
    );
    env.roundtrip(&client);
    let relay = &G_INPUT_MANAGER.pin().relay;
    assert_eq!(relay.popups().len(), 1);
    let found = relay.popup_from_surface(p.server.clone());
    assert!(found.valid());
    assert!(found.pin().get_surface() == p.server);
    // no focused text input: nothing to show it under
    assert!(!found.pin().should_be_rendered());
    assert!(!relay.popup_from_coords(Vector2D::new(1.0, 1.0)).valid());

    popup.send_destroy();
    env.roundtrip(&client);
    assert_eq!(G_INPUT_MANAGER.pin().relay.popups().len(), 0);
}
