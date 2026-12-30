// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The program's globals are thread-locals; its `main` is the test's `main`
// (harness = false), which panics where the program would return an error code.
// The host compositor is the in-process host of tests/wayland_host on a private
// socket; `main` points `$WAYLAND_DISPLAY` at it (and a private
// `$XDG_RUNTIME_DIR`, no `$WAYLAND_SOCKET`) before any thread exists, so the
// backend connects the way it would to a real host.
// The backend options add HyperWM's test session environment (the host names
// the mock DRM device's render node) and a memfd allocator, in place of libgbm
// on a real GPU.
// The program leaves the event loop open after start() and returns; the test
// pumps the backend until the program has seen its first frame and checks what
// it printed.

use std::cell::RefCell;
use std::rc::Rc;

mod common;
mod wayland_host;

use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType,
};
use hyperwm_backend::input::{IKeyboard, IPointer, KeyboardKeyEvent, PointerWarpEvent};
use hyperwm_backend::output::{IOutput, OutputMode, StateEvent};
use hyperwm_drm::DRM_FORMAT_XRGB8888;
use hyperwm_drm_mock::MockDrmConfig;
use hyperwm_utils::memory::{Sp, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use wayland_host::{Command, Host, HostConfig, mem_allocator_factory, pump_until};

fn backend_level_to_string(level: BackendLogLevel) -> &'static str {
    match level {
        BackendLogLevel::Trace => "TRACE",
        BackendLogLevel::Debug => "DEBUG",
        BackendLogLevel::Error => "ERROR",
        BackendLogLevel::Warning => "WARNING",
        BackendLogLevel::Critical => "CRITICAL",
    }
}

fn backend_log(level: BackendLogLevel, msg: String) {
    let line = format!("[backend] [{}] {}", backend_level_to_string(level), msg);
    println!("{line}");
    PRINTED.with(|p| p.borrow_mut().push(line));
}

/// `std::cout << ...`, kept for the checks after the loop.
fn print(line: String) {
    println!("{line}");
    PRINTED.with(|p| p.borrow_mut().push(line));
}

#[derive(Default)]
struct Listeners {
    new_output_listener: ListenerHandle,
    output_frame_listener: ListenerHandle,
    output_state_listener: ListenerHandle,
    mouse_motion_listener: ListenerHandle,
    keyboard_key_listener: ListenerHandle,
    new_mouse_listener: ListenerHandle,
    new_keyboard_listener: ListenerHandle,
}

thread_local! {
    static LISTENERS: RefCell<Listeners> = RefCell::default();
    static OUTPUT: RefCell<Sp<dyn IOutput>> = RefCell::new(Sp::null());
    static PRINTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    static COMMITS: RefCell<Vec<bool>> = const { RefCell::new(Vec::new()) };
}

fn output() -> Sp<dyn IOutput> {
    OUTPUT.with(|o| o.borrow().clone())
}

fn commit() {
    let ok = output().commit();
    COMMITS.with(|c| c.borrow_mut().push(ok));
}

//
fn on_frame() {
    print("[Client] onFrame".to_string());

    let buf = output().output_base().swapchain.pin().next(None);

    output().output_base().state.set_buffer(buf);
    commit();
}

fn on_state(event: &StateEvent) {
    print(format!("[Client] onState with size {}", event.size));

    output().output_base().state.set_enabled(true);
    output()
        .output_base()
        .state
        .set_custom_mode(make_shared(OutputMode {
            pixel_size: event.size,
            ..Default::default()
        }));
    output().output_base().state.set_format(DRM_FORMAT_XRGB8888);

    commit();
}

fn printed(line: &str) -> bool {
    PRINTED.with(|p| p.borrow().iter().any(|l| l == line))
}

fn main() {
    // The host's socket and a private runtime directory, before any thread exists.
    let socket = Host::socket_path("simple-window");
    let runtime_dir = socket
        .parent()
        .expect("host directory")
        .with_file_name("simple-window-runtime");
    std::fs::create_dir_all(&runtime_dir).expect("runtime directory");
    // SAFETY: the process is single-threaded here (harness = false; nothing has spawned a thread yet).
    unsafe {
        std::env::remove_var("WAYLAND_SOCKET");
        std::env::set_var("WAYLAND_DISPLAY", &socket);
        std::env::set_var("XDG_RUNTIME_DIR", &runtime_dir);
    }

    let env = common::TestEnv::new("wl-simple-window", vec![MockDrmConfig::default()]);
    let mut config = HostConfig::new(common::makedev(226, 128));
    config.seat_capabilities = 3; // pointer | keyboard
    let host = Host::start("simple-window", config);
    assert_eq!(host.socket, socket);

    let allocator = Rc::default();
    let options = BackendOptions {
        log_function: Some(std::rc::Rc::new(backend_log)),
        session_environment: Some(env.environment.clone()),
        primary_allocator_factory: Some(mem_allocator_factory(allocator)),
        ..Default::default()
    };

    let mut implementations = Vec::new();
    let wayland_options = BackendImplementationOptions {
        backend_type: BackendType::Wayland,
        backend_request_mode: BackendRequestMode::IfAvailable,
    };
    implementations.push(wayland_options);

    let backend = Backend::create(&implementations, &options);

    let new_output_listener = backend
        .events
        .new_output
        .listen(|new_output: &Sp<dyn IOutput>| {
            OUTPUT.with(|o| *o.borrow_mut() = new_output.clone());

            print(format!(
                "[Client] Got a new output named {}",
                output().output_base().name.get()
            ));

            let frame = output().output_base().events.frame.listen(|_| on_frame());
            let state = output()
                .output_base()
                .events
                .state
                .listen(|event: &StateEvent| on_state(event));
            LISTENERS.with(|l| {
                let mut l = l.borrow_mut(); // leaf
                l.output_frame_listener = frame;
                l.output_state_listener = state;
            });
        });

    let new_mouse_listener = backend
        .events
        .new_pointer
        .listen(|pointer: &Sp<dyn IPointer>| {
            let listener = pointer
                .pointer_base()
                .events
                .warp
                .listen(|event: &PointerWarpEvent| {
                    print(format!("[Client] Mouse warped to {}", event.absolute))
                });
            LISTENERS.with(|l| l.borrow_mut().mouse_motion_listener = listener);
        });

    let new_keyboard_listener =
        backend
            .events
            .new_keyboard
            .listen(|keyboard: &Sp<dyn IKeyboard>| {
                let listener =
                    keyboard
                        .keyboard_base()
                        .events
                        .key
                        .listen(|event: &KeyboardKeyEvent| {
                            print(format!(
                                "[Client] Key {} state: {} ",
                                event.key, event.pressed
                            ))
                        });
                LISTENERS.with(|l| l.borrow_mut().keyboard_key_listener = listener);
            });

    LISTENERS.with(|l| {
        let mut l = l.borrow_mut(); // leaf
        l.new_output_listener = new_output_listener;
        l.new_mouse_listener = new_mouse_listener;
        l.new_keyboard_listener = new_keyboard_listener;
    });

    if !backend.valid() || !backend.start() {
        print("Failed to start the backend".to_string());
        panic!("Failed to start the backend"); // the program would return an error code
    }

    // the event loop, until the first frame and one key.
    assert!(pump_until(&backend, || printed("[Client] onFrame")));
    assert!(pump_until(&backend, || LISTENERS
        .with(|l| l.borrow().keyboard_key_listener.valid())));
    host.send(Command::Key {
        time: 1,
        key: 30,
        pressed: true,
    });
    assert!(pump_until(&backend, || printed(
        "[Client] Key 30 state: true "
    )));

    // What the program printed, from the program's handlers and the Wayland backend.
    assert!(printed("[Client] Got a new output named WAYLAND-1"));
    // the host left the size to the client: 1280x720
    assert!(printed(
        "[Client] onState with size [Vector2D: x: 1280, y: 720]"
    ));
    // onState commits without a buffer (accepted); onFrame commits the
    // swapchain's next buffer, which is null because nothing gave the
    // swapchain a length, so the Wayland backend rejects it
    let commits = COMMITS.with(|c| c.borrow().clone());
    assert_eq!(commits.first(), Some(&true));
    assert_eq!(commits.get(1), Some(&false));
    assert!(printed(
        "[backend] [ERROR] Output WAYLAND-1: pending state rejected: no buffer"
    ));

    LISTENERS.with(|l| *l.borrow_mut() = Listeners::default());
    OUTPUT.with(|o| *o.borrow_mut() = Sp::null());
    drop(backend);
    drop(host);
    drop(env);
    println!("simple_window: ok");
}
