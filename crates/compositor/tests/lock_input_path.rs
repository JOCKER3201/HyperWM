// HyperWM test (fleet Desktop, unit review-input-embed): the session lock in the
// whole input path. Simulated devices (hyperwm-backend's test environment,
// libinput on simulated evdev nodes) drive the input manager while the
// embedded shell holds the session lock, and a client of hyperwm-test-client
// over a socketpair records what its seat receives: while locked no input
// reaches a client, also when the shell element that had the keyboard loses
// it, when the shell panics and is restarted, when a finger touched a client
// before the lock, when a touch sequence is under way as the session locks,
// when the pointer rests on a window as the session locks, and when an
// (invisible) priority dialog lies under the pointer.
//
// Expected values come from the embedding contract (crates/embed: `lock`,
// "Isolation": while locked only the lock screen receives input, and a
// panicking shell leaves the session locked), docs/DESKTOP.md sections 4.4,
// 4.9 and 4.12, wayland.xml (wl_touch.cancel) and the evdev codes, never
// from running the code under test.
//
// Owner (fleet Desktop): unit review-input-embed.

mod embed_support;
mod input_support;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hypertk_evdev::*;
use hyperwm_compositor::embed::registration::{
    G_EMBED_MANAGER, lock_state, start_shell, stop_shell,
};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_embed::geometry::Rect;
use hyperwm_embed::input::{InputDisposition, InputEvent};
use hyperwm_embed::lock::{LockOwner, LockState};
use hyperwm_embed::scene::{Element, InputRegion, SceneCommit, SceneLayer};
use hyperwm_embed::{ElementId, OutputId};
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

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// The shell's scene on `output`: a search field in the panel (element 2)
/// and the lock screen's password field (element 4).
fn commit_scene(log: &SharedLog, output: OutputId) {
    let mut field = Element::new(ElementId(2), SceneLayer::Panel, rect(0.0, 0.0, 400.0, 40.0));
    field.input = InputRegion::Rects(vec![rect(0.0, 0.0, 400.0, 40.0)]);
    let mut password = Element::new(
        ElementId(4),
        SceneLayer::Overlay,
        rect(800.0, 500.0, 320.0, 40.0),
    );
    password.lock_screen = true;
    password.input = InputRegion::Rects(vec![rect(800.0, 500.0, 320.0, 40.0)]);
    let host = log.borrow().host();
    host.commit_scene(SceneCommit::new(output, vec![field, password]))
        .expect("committed");
}

/// Whether a client got keyboard input: an enter or a key.
fn keyboard_input(log: &[SeatEvent]) -> bool {
    log.iter()
        .any(|e| matches!(e, SeatEvent::KeyboardEnter { .. } | SeatEvent::Key { .. }))
}

/// Whether a client got a touch down, motion or up.
fn touch_input(log: &[SeatEvent]) -> bool {
    log.iter().any(|e| {
        matches!(
            e,
            SeatEvent::TouchDown { .. } | SeatEvent::TouchMotion { .. } | SeatEvent::TouchUp { .. }
        )
    })
}

fn tap(f: &Fixture, touch: &TestInputDevice, x: i32, y: i32) {
    f.devices.send(
        touch,
        &[
            (EV_KEY, BTN_TOUCH, 1),
            (EV_ABS, ABS_X, x),
            (EV_ABS, ABS_Y, y),
        ],
    );
    f.devices.send(touch, &[(EV_KEY, BTN_TOUCH, 0)]);
}

#[test]
fn the_keyboard_returns_to_no_client_while_locked() {
    let mut f = Fixture::new("lock-keyboard-return", &[]);
    f.bind_seat_devices();
    let kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("lock return keyboard"));
    // A layer surface with exclusive keyboard interactivity has the focus.
    let layer = f.layer(2, (200, 100), TOP | LEFT, 1);
    assert!(f.take_log().contains(&SeatEvent::KeyboardEnter {
        surface: layer.surf.id()
    }));

    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();
    commit_scene(&shell, OutputId(f.monitor.id.get()));

    // The panel's field takes the keyboard from the client, then the shell
    // locks the session.
    assert_eq!(host.set_keyboard_focus(Some(ElementId(2))), Ok(()));
    assert!(f.take_log().contains(&SeatEvent::KeyboardLeave {
        surface: layer.surf.id()
    }));
    assert_eq!(host.lock(), Ok(()));

    // The field gives the focus up while locked: it does not go back to the
    // client, and the keys typed meanwhile reach nobody.
    assert_eq!(host.set_keyboard_focus(None), Ok(()));
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);
    let log = f.take_log();
    assert!(!keyboard_input(&log), "{log:?}");
    assert!(!G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid());

    // The same once the field leaves the scene.
    assert_eq!(host.set_keyboard_focus(Some(ElementId(4))), Ok(()));
    host.commit_scene(SceneCommit::new(OutputId(f.monitor.id.get()), Vec::new()))
        .expect("committed");
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 0)]);
    let log = f.take_log();
    assert!(!keyboard_input(&log), "{log:?}");

    assert_eq!(host.unlock(), Ok(()));
    stop_shell();
    drop(layer);
}

#[test]
fn a_shell_that_panics_while_locked_hands_no_keys_to_a_client() {
    let mut f = Fixture::new("lock-keyboard-panic", &[]);
    f.bind_seat_devices();
    let kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("lock panic keyboard"));
    let layer = f.layer(2, (200, 100), TOP | LEFT, 1);
    assert!(f.take_log().contains(&SeatEvent::KeyboardEnter {
        surface: layer.surf.id()
    }));

    // The first shell object panics on a key; its successor passes them.
    let shell = shell_answering(|id, e| match (id, e) {
        (0, InputEvent::Key { .. }) => {
            panic!("the test shell panics on purpose while the session is locked")
        }
        _ => InputDisposition::Pass,
    });
    let host = shell.borrow().host();
    commit_scene(&shell, OutputId(f.monitor.id.get()));
    assert_eq!(host.set_keyboard_focus(Some(ElementId(2))), Ok(()));
    assert_eq!(host.lock(), Ok(()));
    f.take_log();

    // The password typed on the lock screen as the shell panics.
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_A, 0)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 1)]);
    f.devices.send(&kb, &[(EV_KEY, KEY_B, 0)]);

    // Restarted, the session still locked by the shell, whose lock screen
    // is gone; the client got neither the focus nor a key.
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 1);
    assert_eq!(
        lock_state(),
        LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true
        }
    );
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    let log = f.take_log();
    assert!(!keyboard_input(&log), "{log:?}");
    assert!(!G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid());

    stop_shell();
    drop(layer);
}

#[test]
fn a_touch_reaches_no_client_while_the_shell_holds_the_lock() {
    let mut f = Fixture::new("lock-touch", &[]);
    f.bind_seat_devices();
    let touch = f.devices.add(&InputDeviceSpec::touchscreen("lock touch"));
    // A background layer surface over the whole output.
    let wallpaper = f.layer(0, (1920, 1080), TOP | LEFT, 0);
    f.take_log();

    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();

    // Unlocked, a tap in the middle reaches the client below (ABS_X
    // 0..999, ABS_Y 0..499 on the 1920x1080 output).
    tap(&f, &touch, 500, 250);
    let log = f.take_log();
    assert!(
        log.iter().any(
            |e| matches!(e, SeatEvent::TouchDown { surface, .. } if *surface == wallpaper.surf.id())
        ),
        "{log:?}"
    );

    // Locked by the shell, which has no lock surface: the same tap reaches
    // nobody, the client touched before the lock included (not even the
    // frames of the touch device, which go to the seat's touch focus).
    assert_eq!(host.lock(), Ok(()));
    f.take_log();
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .state
            .borrow()
            .touch_focus_resource
            .valid()
    );
    tap(&f, &touch, 500, 250);
    tap(&f, &touch, 100, 400);
    let log = f.take_log();
    assert!(!touch_input(&log), "{log:?}");
    assert!(
        !G_SEAT_MANAGER
            .pin()
            .state
            .borrow()
            .touch_focus_resource
            .valid()
    );

    // Unlocked, taps reach the client again.
    assert_eq!(host.unlock(), Ok(()));
    tap(&f, &touch, 500, 250);
    let log = f.take_log();
    assert!(
        log.iter().any(
            |e| matches!(e, SeatEvent::TouchDown { surface, .. } if *surface == wallpaper.surf.id())
        ),
        "{log:?}"
    );
    stop_shell();
    drop(wallpaper);
}

#[test]
fn a_touch_under_way_ends_cancelled_when_the_session_locks() {
    let mut f = Fixture::new("lock-touch-under-way", &[]);
    f.bind_seat_devices();
    let touch = f
        .devices
        .add(&InputDeviceSpec::touchscreen("lock moving touch"));
    let wallpaper = f.layer(0, (1920, 1080), TOP | LEFT, 0);
    f.take_log();

    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();

    // A finger goes down on the client.
    f.devices.send(
        &touch,
        &[
            (EV_KEY, BTN_TOUCH, 1),
            (EV_ABS, ABS_X, 500),
            (EV_ABS, ABS_Y, 250),
        ],
    );
    let log = f.take_log();
    assert!(
        log.iter().any(|e| matches!(e, SeatEvent::TouchDown { .. })),
        "{log:?}"
    );

    // The session locks with the finger down: the client's touch sequence
    // ends cancelled, and the finger's motion and lift reach it no more.
    assert_eq!(host.lock(), Ok(()));
    let log = f.take_log();
    assert_eq!(
        log.iter().filter(|e| **e == SeatEvent::TouchCancel).count(),
        1,
        "{log:?}"
    );
    f.devices
        .send(&touch, &[(EV_ABS, ABS_X, 600), (EV_ABS, ABS_Y, 300)]);
    f.devices.send(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
    let log = f.take_log();
    assert!(!touch_input(&log), "{log:?}");

    assert_eq!(host.unlock(), Ok(()));
    stop_shell();
    drop(wallpaper);
}

#[test]
fn the_pointer_leaves_the_client_when_the_session_locks() {
    use hyperwm_compositor::config::config_value::ConfigData;
    use hyperwm_utils::math::CBox;

    let mut f = Fixture::new(
        "lock-pointer",
        &[("input:force_no_accel", ConfigData::Int(1))],
    );
    f.bind_seat_devices();
    let _kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("lock pointer keyboard"));
    let mouse = f.devices.add(&InputDeviceSpec::mouse("lock pointer mouse"));
    let (window, surf) = f.window("app", CBox::new(0.0, 0.0, 960.0, 1080.0));
    f.move_to(&mouse, 300.0, 300.0);
    f.move_to(&mouse, 310.0, 300.0);
    assert!(G_SEAT_MANAGER.pin().state.borrow().pointer_focus == surf.server);

    // The shell locks: the window loses the pointer at once, not at the
    // next motion.
    let shell = shell_answering(|_, _| InputDisposition::Pass);
    let host = shell.borrow().host();
    f.take_log();
    assert_eq!(host.lock(), Ok(()));
    let log = f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerLeave { surface: surf.id() }),
        "{log:?}"
    );

    // A click and a scroll without a motion reach nobody.
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    f.devices.send(&mouse, &[(EV_REL, REL_WHEEL, 1)]);
    let log = f.take_log();
    assert!(
        !log.iter().any(|e| matches!(
            e,
            SeatEvent::PointerEnter { .. }
                | SeatEvent::PointerButton { .. }
                | SeatEvent::PointerAxis { .. }
        )),
        "{log:?}"
    );

    assert_eq!(host.unlock(), Ok(()));
    stop_shell();
    drop(window);
}

// --- A priority dialog while locked ---
//
// The permission and ANR prompts are `hyperwm-dialog` windows with
// focus priority (the async dialog box's priority boxes), which take the pointer
// before everything else. While locked windows are not drawn, so such a
// prompt is invisible and must take no input: a click on the lock screen
// could answer it. `hyperwm-dialog` is looked up in PATH, which is
// process-wide, so the scenario runs in a child process of this test binary
// with a private PATH under CARGO_TARGET_TMPDIR, as helpers_misc.rs runs the
// AsyncDialogBox scenarios; there `hyperwm-dialog` is a copy of the
// hyperwm-test-dialog helper (tests/dialog_support), which hangs for the
// title "hang" until the test kills the process it started.

/// The variable that tells the child test to run.
const SCENARIO_ENV: &str = "HYPERWM_TEST_LOCK_INPUT_SCENARIO";

fn dialog_path_dir() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("lock-input-path")
        .join("priority-dialog")
}

#[test]
fn a_priority_dialog_takes_no_input_while_locked() {
    let dir = dialog_path_dir();
    std::fs::create_dir_all(&dir).expect("private PATH directory");
    let test = "a_priority_dialog_takes_no_input_while_locked_child";
    let output = std::process::Command::new(std::env::current_exe().expect("own test binary"))
        .args([test, "--exact", "--test-threads=1", "--nocapture"])
        .env("PATH", &dir)
        .env(SCENARIO_ENV, "priority-dialog")
        .stdin(std::process::Stdio::null())
        .output()
        .expect("run the child test");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "child test {test} failed:\n{stdout}\n{stderr}"
    );
    // The child really ran its test (it is not filtered out).
    assert!(
        stdout.contains("1 passed"),
        "child test {test} did not run:\n{stdout}\n{stderr}"
    );
}

#[test]
fn a_priority_dialog_takes_no_input_while_locked_child() {
    use hyperwm_compositor::config::config_value::ConfigData;
    use hyperwm_compositor::helpers::async_dialog_box::AsyncDialogBox;
    use hyperwm_utils::math::CBox;

    if std::env::var(SCENARIO_ENV).ok().as_deref() != Some("priority-dialog") {
        return;
    }
    std::fs::copy(
        env!("CARGO_BIN_EXE_hyperwm-test-dialog"),
        dialog_path_dir().join("hyperwm-dialog"),
    )
    .expect("copy the test dialog");

    let mut f = Fixture::new(
        "lock-priority-dialog",
        &[("input:force_no_accel", ConfigData::Int(1))],
    );
    f.bind_seat_devices();
    let _kb = f
        .devices
        .add(&InputDeviceSpec::keyboard("lock dialog keyboard"));
    let mouse = f.devices.add(&InputDeviceSpec::mouse("lock dialog mouse"));
    let (window, surf) = f.window("hyperwm-dialog", CBox::new(0.0, 0.0, 960.0, 1080.0));

    // A permission prompt: a priority dialog box, whose process owns the
    // window.
    let dialog = AsyncDialogBox::create(
        "hang",
        "Allow screen capture?",
        vec!["Deny".into(), "Allow".into()],
    );
    assert!(dialog.valid());
    dialog.priority.set(true);
    assert!(dialog.open().valid());
    // The process this test started goes when the test ends, also when an
    // assertion fails.
    struct KillOnDrop(hyperwm_utils::memory::Sp<AsyncDialogBox>);
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            self.0.kill();
        }
    }
    let _kill = KillOnDrop(dialog.clone());
    let pid = dialog.get_pid();
    assert!(pid > 0, "the dialog has no pid");
    input_support::desktop_state_support::backend_of(&window)
        .pid
        .set(pid);
    assert!(window.priority_focus());

    // Locked: the pointer over the prompt and a click there reach nobody.
    G_SESSION_LOCK_MANAGER.pin().shell_lock();
    f.take_log();
    f.move_to(&mouse, 300.0, 300.0);
    f.move_to(&mouse, 310.0, 300.0);
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let log = f.take_log();
    assert!(
        !log.iter().any(|e| matches!(
            e,
            SeatEvent::PointerEnter { .. }
                | SeatEvent::PointerButton { .. }
                | SeatEvent::KeyboardEnter { .. }
        )),
        "{log:?}"
    );
    assert!(G_SEAT_MANAGER.pin().state.borrow().pointer_focus != surf.server);

    // Unlocked, the prompt takes the pointer before everything else again.
    assert!(G_SESSION_LOCK_MANAGER.pin().shell_unlock());
    f.move_to(&mouse, 320.0, 300.0);
    assert!(G_SEAT_MANAGER.pin().state.borrow().pointer_focus == surf.server);

    drop(window);
}
