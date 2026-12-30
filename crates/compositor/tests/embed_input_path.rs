// HyperWM test (fleet Desktop, unit embed-desktop): the
// embedded shell inside the whole input path. Simulated devices
// (hyperwm-backend's test environment, libinput on simulated evdev nodes)
// drive the input manager, which emits the cancellable input events the
// shell is offered first (docs/DESKTOP.md sections 4.4 and 4.12); a client
// of hyperwm-test-client over a socketpair records what its seat receives,
// so the tests see what the shell consumed never reach the client. Also the
// layer surfaces of a layer-shell client in the snapshot and the events,
// and a shell that panics on a key while the client keeps getting input.
//
// Expected values come from the embedding contract (crates/embed: `input`,
// `scene`, `layer`, "Isolation"), wayland.xml, wlr-layer-shell-unstable-v1
// and the evdev codes, never from running the code under test.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.

mod embed_support;
mod input_support;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hypertk_evdev::*;
use hyperwm_compositor::embed::registration::{
    G_EMBED_MANAGER, shell_active, start_shell, stop_shell,
};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_embed::geometry::{Edges, Rect};
use hyperwm_embed::input::{ButtonState, InputDisposition, InputEvent, KeyState};
use hyperwm_embed::layer::{KeyboardInteractivity, LayerLevel};
use hyperwm_embed::scene::{Element, SceneCommit, SceneLayer};
use hyperwm_embed::{ElementId, Event, LayerId, OutputId};
use input_support::*;

/// A shell whose answer to each input event `answer` decides.
fn shell_answering(answer: impl Fn(usize, &InputEvent) -> InputDisposition + 'static) -> SharedLog {
    let log = new_log();
    let hooks = Hooks {
        on_input: Some(Box::new(move |id, _, event| answer(id, event))),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());
    log
}

/// The keys the client's keyboard received, as (evdev code, pressed).
fn keys(log: &[SeatEvent]) -> Vec<(u32, bool)> {
    log.iter()
        .filter_map(|e| match e {
            SeatEvent::Key { key, pressed } => Some((*key, *pressed)),
            _ => None,
        })
        .collect()
}

/// The keys the shell was offered, as (evdev code, pressed).
fn offered_keys(log: &SharedLog, id: usize) -> Vec<(u32, bool)> {
    log.borrow()
        .inputs_of(id)
        .iter()
        .filter_map(|e| match e {
            InputEvent::Key { keycode, state, .. } => Some((*keycode, *state == KeyState::Pressed)),
            _ => None,
        })
        .collect()
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// The options of the pointer tests: libinput's unaccelerated motion (the
/// simulated mouse's counts are logical pixels).
fn no_accel() -> Vec<(
    &'static str,
    hyperwm_compositor::config::config_value::ConfigData,
)> {
    vec![(
        "input:force_no_accel",
        hyperwm_compositor::config::config_value::ConfigData::Int(1),
    )]
}

#[test]
fn keys_the_shell_consumes_never_reach_the_client() {
    let mut f = Fixture::new("embed-keys", &[]);
    f.bind_seat_devices();
    let kb = f.devices.add(&InputDeviceSpec::keyboard("embed keyboard"));
    // A layer surface with exclusive keyboard interactivity has the focus.
    let layer = f.layer(2, (200, 100), TOP | LEFT, 1);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::KeyboardEnter {
            surface: layer.surf.id()
        }),
        "{log:?}"
    );

    // The shell keeps KEY_A and passes the rest.
    let shell = shell_answering(|_, e| match e {
        InputEvent::Key { keycode, .. } if *keycode == u32::from(KEY_A) => {
            InputDisposition::Consume
        }
        _ => InputDisposition::Pass,
    });
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 0)]);

    // The shell saw every key first, evdev codes without xkb's offset.
    let a = u32::from(KEY_A);
    let b = u32::from(KEY_B);
    assert_eq!(
        offered_keys(&shell, 0),
        vec![(a, true), (a, false), (b, true), (b, false)]
    );
    // The client got only what the shell passed.
    let log = f.take_log();
    assert_eq!(keys(&log), vec![(b, true), (b, false)], "{log:?}");

    // Without the shell every key reaches the client again.
    stop_shell();
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);
    assert_eq!(keys(&f.take_log()), vec![(a, true), (a, false)]);
    drop(layer);
}

#[test]
fn the_pointer_over_a_shell_element_leaves_clients() {
    let mut f = Fixture::new("embed-pointer", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("embed mouse"));
    let bar = f.layer(2, (200, 100), TOP | LEFT, 0);

    // A shell notification over the bar's left half (an overlay element
    // lies over every layer surface but overlay ones).
    let shell = shell_answering(|_, e| match e {
        InputEvent::PointerButton { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    let host = shell.borrow().host();
    let out = OutputId(f.monitor.id.get());
    host.commit_scene(SceneCommit::new(
        out,
        vec![Element::new(
            ElementId(1),
            SceneLayer::Overlay,
            rect(0.0, 0.0, 100.0, 100.0),
        )],
    ))
    .expect("committed");
    // The shell puts the cursor at the output's top left (`Host::warp_cursor`).
    host.warp_cursor(hyperwm_embed::geometry::Point { x: 0.0, y: 0.0 })
        .expect("warped");
    // The bar has the pointer.
    G_SEAT_MANAGER.pin().set_pointer_focus(
        bar.surf.server.clone(),
        &hyperwm_utils::math::Vector2D::new(10.0, 10.0),
    );
    let log = f.take_log();
    assert!(
        log.iter().any(
            |e| matches!(e, SeatEvent::PointerEnter { surface, .. } if *surface == bar.surf.id())
        ),
        "{log:?}"
    );

    // Over the element the pointer leaves the client.
    f.devices
        .send(&mouse, &[(EV_REL, REL_X, 50), (EV_REL, REL_Y, 40)]);
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerLeave {
            surface: bar.surf.id()
        }),
        "{log:?}"
    );
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::PointerEnter { .. })),
        "{log:?}"
    );
    assert!(!G_SEAT_MANAGER.pin().state.borrow().pointer_focus.valid());
    // The shell was offered the motion at the cursor's position, with the
    // device's deltas.
    let offered = shell.borrow().inputs_of(0);
    assert!(
        offered.iter().any(|e| matches!(
            e,
            InputEvent::PointerMotion { position, unaccelerated, device, .. }
                if position.x == 50.0 && position.y == 40.0
                    && unaccelerated.x == 50.0 && unaccelerated.y == 40.0
                    && device.is_some()
        )),
        "{offered:?}"
    );

    // A click there is the shell's: no button reaches a client.
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert!(shell.borrow().inputs_of(0).iter().any(|e| matches!(
        e,
        InputEvent::PointerButton { button, state: ButtonState::Pressed, .. } if *button == u32::from(BTN_LEFT)
    )));
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::PointerButton { .. })),
        "{log:?}"
    );
    stop_shell();
    drop(bar);
}

#[test]
fn a_touch_the_shell_consumes_reaches_no_client() {
    let mut f = Fixture::new("embed-touch", &[]);
    f.bind_seat_devices();
    let touch = f.devices.add(&InputDeviceSpec::touchscreen("embed touch"));
    // A background layer surface over the whole output.
    let wallpaper = f.layer(0, (1920, 1080), TOP | LEFT, 0);
    f.take_log();

    let shell = shell_answering(|_, e| match e {
        InputEvent::TouchDown { .. } | InputEvent::TouchUp { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    let out = OutputId(f.monitor.id.get());
    // The finger near the top left of the panel (ABS_X 0..999, ABS_Y
    // 0..499 on the 1920x1080 output the device is mapped to).
    f.devices.send(
        &touch,
        &[
            (EV_KEY, BTN_TOUCH, 1),
            (EV_ABS, ABS_X, 100),
            (EV_ABS, ABS_Y, 50),
        ],
    );
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);

    let offered = shell.borrow().inputs_of(0);
    let down = offered
        .iter()
        .find_map(|e| match e {
            InputEvent::TouchDown {
                position, output, ..
            } => Some((*position, *output)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("a touch down: {offered:?}"));
    // On the focused monitor, in global logical coordinates: a tenth of the
    // width and of the height in.
    assert_eq!(down.1, Some(out));
    assert!(
        (down.0.x - 192.0).abs() < 4.0 && (down.0.y - 108.0).abs() < 4.0,
        "{down:?}"
    );
    assert!(
        offered
            .iter()
            .any(|e| matches!(e, InputEvent::TouchUp { .. })),
        "{offered:?}"
    );
    // The client's touch got nothing.
    let log = f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::TouchDown { .. } | SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
    stop_shell();
    drop(wallpaper);
}

#[test]
fn layer_surfaces_in_the_snapshot_and_the_events() {
    let f = Fixture::new("embed-layers", &[]);
    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();
    let out = OutputId(f.monitor.id.get());

    // A panel along the top edge with an exclusive zone of 30.
    let panel = f.layer(2, (0, 30), TOP | LEFT | RIGHT, 2);
    panel.layer_surface.send_set_exclusive_zone(30);
    panel.surf.surface.send_commit();
    f.roundtrip();

    let id = LayerId(panel.view().addr() as u64);
    let opened = shell
        .borrow()
        .events_of(0)
        .into_iter()
        .find_map(|e| match e {
            Event::LayerOpened(info) => Some(info),
            _ => None,
        })
        .expect("LayerOpened");
    assert_eq!(opened.id, id);
    assert_eq!(opened.namespace, "input-test");
    assert_eq!(opened.output, Some(out));
    assert_eq!(opened.level, LayerLevel::Top);
    assert_eq!(
        opened.keyboard_interactivity,
        KeyboardInteractivity::OnDemand
    );
    assert!(
        opened.anchors.top && opened.anchors.left && opened.anchors.right && !opened.anchors.bottom
    );
    assert!(opened.mapped);

    // The host lists it with its exclusive zone and its arranged geometry.
    let layers = host.layers();
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].id, id);
    assert_eq!(layers[0].exclusive_zone, 30);
    assert_eq!(layers[0].geometry, rect(0.0, 0.0, 1920.0, 30.0));
    // Its exclusive zone is the output's layer reserved area, reported.
    let reserved = Edges {
        top: 30,
        right: 0,
        bottom: 0,
        left: 0,
    };
    assert_eq!(
        host.output(out).expect("the output").layer_reserved,
        reserved
    );
    assert!(shell.borrow().events_of(0).iter().any(
        |e| matches!(e, Event::OutputChanged(o) if o.id == out && o.layer_reserved == reserved)
    ));

    // Closing it reports it.
    drop(panel);
    f.roundtrip();
    assert!(
        shell
            .borrow()
            .events_of(0)
            .contains(&Event::LayerClosed(id))
    );
    stop_shell();
}

#[test]
fn a_changed_colour_description_of_an_output_is_reported() {
    use hyperwm_compositor::helpers::cm_type::CmType;
    use hyperwm_compositor::helpers::transfer_function::Tf;
    use hyperwm_embed::color::TransferFunction;

    let f = Fixture::new("embed-output-color", &[]);
    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();
    let out = OutputId(f.monitor.id.get());
    assert_eq!(
        host.output(out).expect("the output").color.transfer,
        TransferFunction::Srgb
    );

    // HDR switched on (a rule, or automatic HDR for a fullscreen window):
    // OutputChanged with the PQ description
    f.monitor.apply_cm_type(CmType::Hdr, Tf::Default);
    assert!(shell.borrow().events_of(0).iter().any(
        |e| matches!(e, Event::OutputChanged(o) if o.id == out && o.color.transfer == TransferFunction::St2084Pq)
    ));
    assert_eq!(
        host.output(out).expect("the output").color.transfer,
        TransferFunction::St2084Pq
    );

    // and off again
    f.monitor.apply_cm_type(CmType::Srgb, Tf::Default);
    assert!(matches!(
        shell.borrow().events_of(0).last(),
        Some(Event::OutputChanged(o)) if o.id == out && o.color.transfer == TransferFunction::Srgb
    ));
    stop_shell();
}

#[test]
fn a_shell_that_panics_on_a_key_is_restarted_and_the_client_keeps_its_input() {
    let mut f = Fixture::new("embed-panic", &[]);
    f.bind_seat_devices();
    let kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("embed panic keyboard"));
    let layer = f.layer(2, (200, 100), TOP | LEFT, 1);
    f.take_log();

    // The first shell object panics on every key; its successor passes them.
    let shell = shell_answering(|id, e| match (id, e) {
        (0, InputEvent::Key { .. }) => panic!("the test shell panics on purpose during input"),
        _ => InputDisposition::Pass,
    });
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);

    // The panicking call returned: the shell was restarted and the client
    // got the key all the same.
    assert!(shell_active());
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 1);
    assert_eq!(shell.borrow().created(), 2);
    let a = u32::from(KEY_A);
    assert_eq!(keys(&f.take_log()), vec![(a, true), (a, false)]);
    // The new shell is offered the next key.
    assert_eq!(offered_keys(&shell, 1), vec![(a, false)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 1)]);
    assert_eq!(
        offered_keys(&shell, 1).last(),
        Some(&(u32::from(KEY_B), true))
    );
    assert_eq!(keys(&f.take_log()), vec![(u32::from(KEY_B), true)]);
    stop_shell();
    drop(layer);
}

#[test]
fn a_popup_grab_keeps_relative_motion_from_clients() {
    use hyperwm_embed::input::GrabKind;
    use hyperwm_test_client::client::relative_pointer_unstable_v1::{
        CcZwpRelativePointerManagerV1, CcZwpRelativePointerV1,
        ZWP_RELATIVE_POINTER_MANAGER_V1_INTERFACE,
    };
    use std::cell::Cell;
    use std::rc::Rc;

    let mut f = Fixture::new("embed-grab-relative", &no_accel());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("embed grab mouse"));
    let (_window, surf) = f.window(
        "app",
        hyperwm_utils::math::CBox::new(0.0, 0.0, 960.0, 1080.0),
    );
    // The client follows relative motion (as a game with a locked pointer).
    let manager =
        CcZwpRelativePointerManagerV1::new(f.bind(&ZWP_RELATIVE_POINTER_MANAGER_V1_INTERFACE, 1));
    let relative = CcZwpRelativePointerV1::new(
        manager
            .send_get_relative_pointer(f.pointer.as_ref().expect("wl_pointer"))
            .expect("get_relative_pointer"),
    );
    let motions = Rc::new(Cell::new(0u32));
    let m = motions.clone();
    relative.set_relative_motion(move |_, _, _, _, _, _, _| m.set(m.get() + 1));
    f.roundtrip();

    f.move_to(&mouse, 300.0, 300.0);
    f.move_to(&mouse, 310.0, 300.0);
    f.roundtrip();
    assert!(G_SEAT_MANAGER.pin().state.borrow().pointer_focus == surf.server);
    assert!(motions.get() > 0);

    // A popup grab of the shell: pointer events go to the shell and to
    // nobody else, relative motion included, though the seat's pointer
    // focus is still the window.
    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();
    let out = OutputId(f.monitor.id.get());
    host.commit_scene(SceneCommit::new(
        out,
        vec![Element::new(
            ElementId(5),
            SceneLayer::Overlay,
            rect(1500.0, 50.0, 400.0, 300.0),
        )],
    ))
    .expect("committed");
    let grab = host
        .grab_input(ElementId(5), GrabKind::Popup)
        .expect("grabbed");
    motions.set(0);
    f.move_to(&mouse, 320.0, 300.0);
    f.move_to(&mouse, 330.0, 310.0);
    f.roundtrip();
    assert_eq!(motions.get(), 0);
    assert!(
        shell
            .borrow()
            .inputs_of(0)
            .iter()
            .any(|e| matches!(e, InputEvent::PointerMotion { .. }))
    );

    // Released, the window gets relative motion again.
    assert_eq!(host.release_grab(grab), Ok(()));
    f.move_to(&mouse, 340.0, 310.0);
    f.roundtrip();
    assert!(motions.get() > 0);
    stop_shell();
    drop(relative);
    drop(manager);
}

#[test]
fn a_touch_the_shell_keeps_makes_no_long_press_right_click() {
    // The touch long-press right click starts the
    // long press after `send_touch_down`: only a touch that went to a client
    // becomes a right click, not one the shell kept.
    let mut f = Fixture::new(
        "embed-long-press",
        &[
            (
                "input:touchdevice:long_press_right_click",
                hyperwm_compositor::config::config_value::ConfigData::Int(1),
            ),
            (
                "input:touchdevice:long_press_time",
                hyperwm_compositor::config::config_value::ConfigData::Int(100),
            ),
        ],
    );
    f.bind_seat_devices();
    let layer = f.layer(2, (600, 300), TOP | LEFT, 0);
    // The seat needs a pointer for the long press's click.
    let _mouse = f
        .devices
        .add(&InputDeviceSpec::mouse("embed long press pointer"));
    let touch = f
        .devices
        .add(&InputDeviceSpec::touchscreen("embed long press touch"));

    // A tap on the client: its surface is the last one a touch went to.
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 100),
            (EV_ABS, ABS_Y, 50),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
    let log = f.take_log();
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchDown { .. })),
        "{log:?}"
    );

    // The shell keeps the next touch and declines its long press.
    let shell = shell_answering(|_, e| match e {
        InputEvent::TouchDown { .. }
        | InputEvent::TouchMotion { .. }
        | InputEvent::TouchUp { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    f.devices.send(
        &touch,
        &[
            (EV_ABS, ABS_X, 110),
            (EV_ABS, ABS_Y, 60),
            (EV_KEY, BTN_TOUCH, 1),
        ],
    );
    f.run_for(300);
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);

    // No right click: neither the client nor the shell got a button.
    let log = f.take_log();
    assert!(
        !log.iter().any(|e| matches!(
            e,
            SeatEvent::PointerButton { .. } | SeatEvent::TouchDown { .. }
        )),
        "{log:?}"
    );
    let offered = shell.borrow().inputs_of(0);
    assert!(
        !offered
            .iter()
            .any(|e| matches!(e, InputEvent::PointerButton { .. })),
        "{offered:?}"
    );
    stop_shell();
    drop(layer);
}

// ---------------------------------------------------------------------------
// Keys reach the shell after the compositor's bindings (contract 1.8)
// ---------------------------------------------------------------------------

/// Installs a keybind manager when none runs and adds a binding on `keys`
/// with `flags`; returns the count of its runs.
fn binding(
    keys: &[&str],
    flags: hyperwm_compositor::keybinds::bind::BindFlags,
) -> std::rc::Rc<std::cell::Cell<u32>> {
    use hyperwm_compositor::keybinds::bind::{Bind, BindResult, ExtraBindArgs};
    use hyperwm_compositor::keybinds::manager::{KeybindManager, mgr as keybind_mgr};
    use std::cell::Cell;
    use std::rc::Rc;
    if !keybind_mgr().valid() {
        keybind_mgr().set(hyperwm_utils::memory::make_unique(KeybindManager::new()));
    }
    let runs = Rc::new(Cell::new(0u32));
    let r = runs.clone();
    let bind = Bind::make(
        keys.iter().map(|k| (*k).to_string()).collect(),
        flags,
        Some(Rc::new(move || {
            r.set(r.get() + 1);
            BindResult::default()
        })),
        ExtraBindArgs::default(),
    )
    .expect("a binding");
    keybind_mgr().pin().add_bind(bind);
    runs
}

#[test]
fn a_key_a_binding_takes_is_not_offered_to_the_shell() {
    let mut f = Fixture::new("embed-bound-key", &[]);
    f.bind_seat_devices();
    let kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("embed bound keyboard"));
    // A layer surface with exclusive keyboard interactivity has the focus.
    let layer = f.layer(2, (200, 100), TOP | LEFT, 1);
    f.take_log();
    let runs = binding(&["b"], 0);

    // The shell keeps every key it is offered (it has the keyboard).
    let shell = shell_answering(|_, e| match e {
        InputEvent::Key { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 0)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);

    // The binding ran on B; the shell was offered only the unbound key.
    assert_eq!(runs.get(), 1, "the binding ran");
    let a = u32::from(KEY_A);
    assert_eq!(offered_keys(&shell, 0), vec![(a, true), (a, false)]);
    // No client got either key: B went to the binding, A to the shell.
    assert_eq!(keys(&f.take_log()), Vec::<(u32, bool)>::new());
    stop_shell();
    drop(layer);
}

#[test]
fn the_release_of_a_press_the_shell_kept_reaches_it_after_a_binding() {
    // The shell kept a press that no binding took; a binding then runs on the
    // key's release (here a release binding added while the key is down). The
    // shell is offered the release either way, so that presses and releases
    // stay paired for it; no client gets either.
    let mut f = Fixture::new("embed-release-bind", &[]);
    f.bind_seat_devices();
    let kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("embed release keyboard"));
    let layer = f.layer(2, (200, 100), TOP | LEFT, 1);
    f.take_log();
    let shell = shell_answering(|_, e| match e {
        InputEvent::Key { .. } => InputDisposition::Consume,
        _ => InputDisposition::Pass,
    });
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 1)]);
    let runs = binding(
        &["b"],
        hyperwm_compositor::keybinds::bind::BIND_FLAG_RELEASE,
    );
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 0)]);

    assert_eq!(runs.get(), 1, "the release binding ran");
    let b = u32::from(KEY_B);
    assert_eq!(offered_keys(&shell, 0), vec![(b, true), (b, false)]);
    assert_eq!(keys(&f.take_log()), Vec::<(u32, bool)>::new());
    stop_shell();
    drop(layer);
}
