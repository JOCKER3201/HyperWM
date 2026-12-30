// HyperWM test (unit embed): the compositor's side of
// hyperwm-embed with a test shell. The embedded shell is the compositor's
// extension mechanism, so
// these tests register a shell: registration and its snapshot, events
// forwarded from the event bus, dispatchers both ways through the registry,
// the session lock, and the host's answers without a desktop, including the
// drawing's answers without a renderer or Vulkan device. The desktop model,
// input and gestures are tested in tests/embed_desktop.rs and
// tests/embed_input.rs (fleet Desktop).
//
// Expected values come from the embedding contract's documentation
// (crates/embed), docs/SKELETON.md section 4.11, and the event bus and
// config actions sources, never from running the code under test.

mod embed_support;

use std::cell::RefCell;
use std::rc::Rc;

use embed_support::{Hooks, default_policy, factory, install_default_options, new_log};
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::registry;
use hyperwm_compositor::embed::isolation::in_shell_call;
use hyperwm_compositor::embed::registration::{
    G_EMBED_MANAGER, shell_active, start_shell, stop_shell,
};
use hyperwm_compositor::embed::snapshot::snapshot;
use hyperwm_compositor::event::event_bus::{
    CustomEvent, CustomEventType, ValidVariant, bus, reset_bus,
};
use hyperwm_compositor::shared_defs;
use hyperwm_embed::events::CustomArg;
use hyperwm_embed::lock::{LockOwner, LockState};
use hyperwm_embed::{
    CONTRACT_VERSION, DispatchOutcome, ElementId, Event, Host, HostError, OutputId, WindowId,
};
use hyperwm_utils::memory::make_shared;

/// Tears down what a test set up on this thread.
fn teardown() {
    stop_shell();
    reset_bus();
}

#[test]
fn registers_with_snapshot() {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());

    assert!(shell_active());
    {
        let log = log.borrow();
        assert_eq!(log.entries, vec!["created 0", "registered 0"]);
        let snap = log.snapshot_of(0);
        assert_eq!(snap.restarts, 0);
        assert_eq!(snap.host.contract, CONTRACT_VERSION);
        // The workspace version (docs: every project stays at 0.0.1).
        assert_eq!(snap.host.version, "0.0.1");
        assert_eq!(snap.lock, LockState::Unlocked);
        assert_eq!(snap.submap, "");
        // No desktop exists in this test: no monitor, workspace, window or
        // layer surface.
        assert!(snap.outputs.is_empty());
        assert!(snap.workspaces.is_empty());
        assert!(snap.windows.is_empty());
        assert!(snap.layers.is_empty());
        assert_eq!(snap.focus.window, None);
        assert!(snap.focus.history.is_empty());
    }

    let registration = G_EMBED_MANAGER.pin().registration().expect("registered");
    assert_eq!(registration.name, "test-shell");
    assert!(registration.features.lock_screen);

    // The host answers the same snapshot.
    let host = log.borrow().host();
    assert_eq!(host.snapshot(), snapshot());
    assert_eq!(host.info(), snapshot().host);

    stop_shell();
    assert!(!shell_active());
    assert!(!G_EMBED_MANAGER.valid());
    assert_eq!(
        log.borrow().entries,
        vec!["created 0", "registered 0", "unregistering 0", "dropped 0"]
    );
    reset_bus();
}

#[test]
fn forwards_config_reloaded_and_submap() {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());

    bus().events.config.reloaded.emit(());
    bus().events.keybinds.submap.emit("resize".to_string());
    bus().events.keybinds.submap.emit(String::new());
    bus().events.exit.emit(());

    assert_eq!(
        log.borrow().events_of(0),
        vec![
            Event::ConfigReloaded,
            Event::Submap("resize".into()),
            Event::Submap(String::new()),
            Event::Exit
        ]
    );

    // Nothing is forwarded once the shell is gone.
    stop_shell();
    bus().events.config.reloaded.emit(());
    assert_eq!(log.borrow().events.len(), 4);
    reset_bus();
}

#[test]
fn forwards_screencast_state() {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());

    // `screenshare.state` carries (active, e_screenshare_type, owner).
    bus()
        .events
        .screenshare
        .state
        .emit((true, 1, "obs".to_string()));
    assert_eq!(
        log.borrow().events_of(0),
        vec![Event::Screencast {
            active: true,
            kind: 1,
            owner: "obs".into()
        }]
    );
    teardown();
}

#[test]
fn forwards_custom_events() {
    let log = new_log();

    // One custom event exists before the shell starts, one is added later.
    let early = make_shared(CustomEvent::new(
        "early".into(),
        vec![CustomEventType::Bool],
    ));
    bus().add_plugin_event(early.clone()).expect("added");

    start_shell(factory(&log, Hooks::default()), default_policy());

    let late = make_shared(CustomEvent::new(
        "late".into(),
        vec![
            CustomEventType::Int,
            CustomEventType::String,
            CustomEventType::Double,
        ],
    ));
    bus().add_plugin_event(late.clone()).expect("added");

    early.emit(&[ValidVariant::Bool(true)]).expect("emitted");
    late.emit(&[
        ValidVariant::Int(42),
        ValidVariant::String("hello".into()),
        ValidVariant::Double(1.5),
    ])
    .expect("emitted");
    // A rejected emission (wrong argument count) reaches nobody.
    assert!(late.emit(&[ValidVariant::Int(1)]).is_err());

    assert_eq!(
        log.borrow().events_of(0),
        vec![
            Event::Custom {
                name: "early".into(),
                args: vec![CustomArg::Bool(true)]
            },
            Event::Custom {
                name: "late".into(),
                args: vec![
                    CustomArg::Int(42),
                    CustomArg::String("hello".into()),
                    CustomArg::Double(1.5)
                ]
            },
        ]
    );

    // A removed event is not forwarded any more.
    bus().remove_plugin_event("late").expect("removed");
    late.emit(&[
        ValidVariant::Int(7),
        ValidVariant::String("x".into()),
        ValidVariant::Double(0.0),
    ])
    .expect("emitted");
    assert_eq!(log.borrow().events.len(), 2);
    teardown();
}

#[test]
fn forwards_identity_events() {
    use hyperwm_utils::memory::{Sp, Wp};

    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());

    // Gone or absent objects: MONITOR_INVALID and WORKSPACE_INVALID (-1),
    // no window, the null address.
    bus().events.monitor.focused.emit(Sp::null());
    bus().events.monitor.removed.emit(Sp::null());
    bus().events.workspace.removed.emit(Wp::null());
    bus()
        .events
        .window
        .active
        .emit((Sp::null(), Default::default()));
    bus()
        .events
        .window
        .bell
        .emit((Sp::null(), Default::default()));
    bus().events.window.close.emit(Sp::null());
    bus().events.layer.closed.emit(Sp::null());

    assert_eq!(
        log.borrow().events_of(0),
        vec![
            Event::OutputFocused(OutputId(-1)),
            Event::OutputRemoved(OutputId(-1)),
            Event::WorkspaceRemoved(hyperwm_embed::WorkspaceId(-1)),
            Event::WindowFocused(None),
            Event::Bell(None),
            Event::WindowClosed(WindowId(0)),
            Event::LayerClosed(hyperwm_embed::LayerId(0)),
        ]
    );
    teardown();
}

#[test]
fn dispatches_through_the_registry() {
    register_builtins(&registry());
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();

    // `submap reset` succeeds and reports the default map
    // (Actions::set_submap).
    assert_eq!(host.dispatch("submap", "reset"), Ok(DispatchOutcome::new()));
    assert_eq!(
        log.borrow().events_of(0),
        vec![Event::Submap(String::new())]
    );

    // An unknown dispatcher is an error, as the registry reports it.
    let expected = registry().dispatch("nosuchdispatcher", "");
    assert!(!expected.success);
    assert_eq!(host.dispatch("nosuchdispatcher", ""), Err(expected.error));
    teardown();
}

#[test]
fn events_raised_during_a_shell_call_arrive_after_it() {
    register_builtins(&registry());
    let log = new_log();
    let hooks = Hooks {
        on_event: Some(Box::new(|_, host, event| {
            assert!(in_shell_call());
            if *event == Event::ConfigReloaded {
                // Both reach the bus during this call; the shell gets them
                // after it returns, in order.
                assert!(host.dispatch("submap", "reset").is_ok());
                bus().events.keybinds.submap.emit("resize".to_string());
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    bus().events.config.reloaded.emit(());
    assert!(!in_shell_call());

    let log_ref = log.borrow();
    assert_eq!(
        log_ref.entries,
        vec![
            "created 0",
            "registered 0",
            "event 0 begin",
            "event 0 end",
            "event 0 begin",
            "event 0 end",
            "event 0 begin",
            "event 0 end",
        ]
    );
    assert_eq!(
        log_ref.events_of(0),
        vec![
            Event::ConfigReloaded,
            Event::Submap(String::new()),
            Event::Submap("resize".into())
        ]
    );
    drop(log_ref);
    teardown();
}

#[test]
fn events_raised_during_registration_arrive_after_it() {
    let log = new_log();
    let hooks = Hooks {
        on_registered: Some(Box::new(|_, _, _| {
            bus().events.config.reloaded.emit(());
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    assert_eq!(
        log.borrow().entries,
        vec!["created 0", "registered 0", "event 0 begin", "event 0 end"]
    );
    assert_eq!(log.borrow().events_of(0), vec![Event::ConfigReloaded]);
    teardown();
}

#[test]
fn shell_registers_its_own_dispatchers() {
    register_builtins(&registry());
    let calls = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = new_log();
    let hook_calls = calls.clone();
    let hooks = Hooks {
        on_registered: Some(Box::new(move |_, host, _| {
            let calls = hook_calls.clone();
            host.register_dispatcher(
                "shelltoggle",
                Rc::new(move |arg: &str| {
                    calls.borrow_mut().push(arg.to_string());
                    let mut outcome = DispatchOutcome::new();
                    outcome.pass_event = arg == "pass";
                    Ok(outcome)
                }),
            )
            .expect("registered");
            host.register_dispatcher(
                "shellfail",
                Rc::new(|arg: &str| Err(format!("bad argument {arg}"))),
            )
            .expect("registered");
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());
    let host = log.borrow().host();

    // Callable through the registry (binds, gestures, hyperctl dispatch)...
    assert!(registry().contains("shelltoggle"));
    let result = registry().dispatch("shelltoggle", "pass");
    assert_eq!(
        result,
        shared_defs::DispatchResult {
            pass_event: true,
            success: true,
            request_release: false,
            error: String::new()
        }
    );
    let failed = registry().dispatch("shellfail", "x");
    assert!(!failed.success);
    assert_eq!(failed.error, "bad argument x");

    // ...and through the host.
    let mut expected = DispatchOutcome::new();
    expected.pass_event = false;
    assert_eq!(host.dispatch("shelltoggle", "overview"), Ok(expected));
    assert_eq!(
        *calls.borrow(),
        vec!["pass".to_string(), "overview".to_string()]
    );

    // Names taken by a built-in or another dispatcher are refused.
    let noop: hyperwm_embed::DispatcherFn = Rc::new(|_: &str| Ok(DispatchOutcome::new()));
    assert_eq!(
        host.register_dispatcher("shelltoggle", noop.clone()),
        Err(HostError::DispatcherExists("shelltoggle".into()))
    );
    assert_eq!(
        host.register_dispatcher("exec", noop.clone()),
        Err(HostError::DispatcherExists("exec".into()))
    );
    assert!(matches!(
        host.register_dispatcher("", noop.clone()),
        Err(HostError::InvalidArgument(_))
    ));
    assert!(matches!(
        host.register_dispatcher("two words", noop),
        Err(HostError::InvalidArgument(_))
    ));

    // The shell removes only its own dispatchers.
    assert_eq!(
        host.unregister_dispatcher("exec"),
        Err(HostError::NoSuchDispatcher("exec".into()))
    );
    assert!(registry().contains("exec"));
    assert_eq!(
        host.unregister_dispatcher("nosuchdispatcher"),
        Err(HostError::NoSuchDispatcher("nosuchdispatcher".into()))
    );
    assert_eq!(host.unregister_dispatcher("shellfail"), Ok(()));
    assert!(!registry().contains("shellfail"));

    // Stopping the shell drops its dispatchers, not the built-ins.
    stop_shell();
    assert!(!registry().contains("shelltoggle"));
    assert!(registry().contains("exec"));
    reset_bus();
}

#[test]
fn lock_and_unlock() {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();

    assert_eq!(host.lock_state(), LockState::Unlocked);
    assert_eq!(host.unlock(), Ok(()));
    assert_eq!(host.lock(), Ok(()));
    let locked = LockState::Locked {
        owner: LockOwner::Shell,
        owner_gone: false,
    };
    assert_eq!(host.lock_state(), locked);
    assert_eq!(snapshot().lock, locked);
    // Locking again changes nothing and reports nothing.
    assert_eq!(host.lock(), Ok(()));
    assert_eq!(host.unlock(), Ok(()));
    assert_eq!(host.lock_state(), LockState::Unlocked);

    assert_eq!(
        log.borrow().events_of(0),
        vec![
            Event::LockChanged(locked),
            Event::LockChanged(LockState::Unlocked)
        ]
    );
    teardown();
}

#[test]
fn answers_without_a_desktop() {
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();

    // Nothing of the desktop exists in this test.
    assert!(host.outputs().is_empty());
    assert_eq!(host.output(OutputId(0)), None);
    assert!(host.windows().is_empty());
    assert_eq!(host.window(WindowId(1)), None);
    assert!(host.workspaces().is_empty());
    assert!(host.layers().is_empty());
    assert_eq!(host.keyboard(), None);
    assert_eq!(host.text_input(), None);
    assert_eq!(host.cursor_position(), Default::default());
    assert_eq!(host.idle_state(), Default::default());
    assert_eq!(host.tablet_mode(), Default::default());
    assert_eq!(
        host.set_output_power(OutputId(0), false),
        Err(HostError::NoSuchOutput(OutputId(0)))
    );
    assert_eq!(
        host.set_keyboard_focus(Some(ElementId(1))),
        Err(HostError::NoSuchElement(ElementId(1)))
    );
    // No element has the focus: returning it is a no-op.
    assert_eq!(host.set_keyboard_focus(None), Ok(()));
    assert_eq!(host.notify_activity(), Ok(()));
    assert!(matches!(
        host.set_rotation_lock(true),
        Err(HostError::Failed(_))
    ));
    // The shell's own inhibitor exists without a desktop.
    let inhibitor = host.inhibit_idle("video").expect("inhibited");
    assert!(host.idle_state().inhibited);
    assert_eq!(host.uninhibit_idle(inhibitor), Ok(()));
    assert!(matches!(
        host.text_input_commit("x"),
        Err(HostError::Failed(_))
    ));

    // Gamma ramps and CTMs need an output.
    assert_eq!(
        host.set_gamma(OutputId(0), None),
        Err(HostError::NoSuchOutput(OutputId(0)))
    );
    assert_eq!(
        host.set_ctm(OutputId(0), None),
        Err(HostError::NoSuchOutput(OutputId(0)))
    );

    // The drawing: this test creates no renderer, so there is no device;
    // frames, effects and window textures need their objects.
    assert!(host.vulkan_device().is_none());
    assert_eq!(
        host.schedule_frame(OutputId(0)),
        Err(HostError::NoSuchOutput(OutputId(0)))
    );
    assert!(matches!(
        host.finish_effect(hyperwm_embed::EffectId(1)),
        Err(HostError::InvalidArgument(_))
    ));
    assert_eq!(host.window_texture(WindowId(1)), None);
    assert_eq!(
        host.watch_window_texture(WindowId(1), true),
        Err(HostError::NoSuchWindow(WindowId(1)))
    );
    assert_eq!(
        host.set_window_transform(WindowId(1), None),
        Err(HostError::NoSuchWindow(WindowId(1)))
    );
    teardown();
}

#[test]
fn a_second_shell_is_refused() {
    let first = new_log();
    let second = new_log();
    start_shell(factory(&first, Hooks::default()), default_policy());
    start_shell(factory(&second, Hooks::default()), default_policy());

    assert_eq!(first.borrow().created(), 1);
    assert_eq!(second.borrow().created(), 0);
    teardown();
}

#[test]
fn a_shell_of_a_newer_contract_is_not_registered() {
    use hyperwm_embed::{ContractVersion, Registration, Shell, Snapshot};

    struct Newer;
    impl Shell for Newer {
        fn registration(&self) -> Registration {
            let mut r = Registration::new("newer");
            r.contract = ContractVersion {
                major: CONTRACT_VERSION.major,
                minor: CONTRACT_VERSION.minor + 1,
            };
            r
        }
        fn registered(&mut self, _: Rc<dyn Host>, _: Snapshot) {
            panic!("a shell the compositor cannot serve is never registered");
        }
    }

    start_shell(Rc::new(|| Box::new(Newer)), default_policy());
    assert!(!shell_active());
    assert_eq!(G_EMBED_MANAGER.pin().restarts(), 0);
    teardown();
}

#[test]
fn stop_requested_inside_a_shell_call_runs_after_it() {
    let log = new_log();
    let hooks = Hooks {
        on_event: Some(Box::new(|_, _, event| {
            if *event == Event::Exit {
                stop_shell();
                // Still inside the call: the shell is not unregistered yet.
                assert!(shell_active());
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    bus().events.exit.emit(());
    assert!(!shell_active());
    assert_eq!(
        log.borrow().entries,
        vec![
            "created 0",
            "registered 0",
            "event 0 begin",
            "event 0 end",
            "unregistering 0",
            "dropped 0"
        ]
    );
    reset_bus();
}

#[test]
fn exec_runs_through_the_executor() {
    install_default_options();
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();

    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("embed-exec");
    std::fs::create_dir_all(&dir).expect("test directory");
    let marker = dir.join(format!("marker-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);

    // `exec` returns the child's pid, as the `exec` dispatcher's spawn does.
    let pid = host
        .exec(&format!("printf launched > '{}'", marker.display()))
        .expect("spawned");
    assert!(pid > 0);
    let status = rustix::process::waitpid(
        rustix::process::Pid::from_raw(pid),
        rustix::process::WaitOptions::empty(),
    )
    .expect("waited for the child this test started");
    assert!(status.is_some());
    assert_eq!(
        std::fs::read_to_string(&marker).expect("the command ran"),
        "launched"
    );
    std::fs::remove_file(&marker).expect("removed");
    teardown();
}

/// A compositor for configuration verification (it touches nothing) with
/// `--locked`, writing its watchdog messages into a pipe; returns the read
/// end.
fn start_locked_compositor() -> std::os::fd::OwnedFd {
    use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
    use hyperwm_utils::memory::make_unique;

    G_COMPOSITOR.set(make_unique(Compositor::new(true)));
    let compositor = G_COMPOSITOR.pin();
    compositor.start_locked.set(true);
    compositor.start_locked_command.set("locker".to_string());
    let (read, write) = rustix::pipe::pipe().expect("pipe");
    assert!(compositor.set_watchdog_fd(std::os::fd::IntoRawFd::into_raw_fd(write)));
    read
}

/// Everything written to the watchdog, after the compositor (and with it
/// the write end) is gone.
fn watchdog_messages(read: std::os::fd::OwnedFd) -> String {
    use std::io::Read;
    hyperwm_compositor::compositor::G_COMPOSITOR.reset();
    let mut text = String::new();
    std::fs::File::from(read)
        .read_to_string(&mut text)
        .expect("read the watchdog pipe");
    text
}

#[test]
fn a_session_started_locked_waits_for_the_shells_lock_screen() {
    use hyperwm_compositor::compositor::G_COMPOSITOR;

    // hyperwm-embed, `lock`: with `--locked` the shell (which has a lock
    // screen) finds the session locked by the shell with the compositor's
    // own locked screen standing in, and takes the lock.
    let read = start_locked_compositor();
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let gone = LockState::Locked {
        owner: LockOwner::Shell,
        owner_gone: true,
    };
    assert_eq!(log.borrow().snapshot_of(0).lock, gone);

    let host = log.borrow().host();
    assert_eq!(host.lock(), Ok(()));
    let locked = LockState::Locked {
        owner: LockOwner::Shell,
        owner_gone: false,
    };
    assert_eq!(host.lock_state(), locked);
    // The lock listener (the compositor's init_server): the lock screen
    // has taken over from the forced lock.
    assert!(!G_COMPOSITOR.pin().start_locked.get());
    assert!(G_COMPOSITOR.pin().start_locked_command.get().is_empty());

    assert_eq!(host.unlock(), Ok(()));
    assert_eq!(
        log.borrow().events_of(0),
        vec![
            Event::LockChanged(locked),
            Event::LockChanged(LockState::Unlocked)
        ]
    );
    teardown();

    // The lock and unlock listeners write "lock" and "unlock".
    assert_eq!(watchdog_messages(read), "lock\nunlock\n");
}

#[test]
fn a_shell_without_a_lock_screen_does_not_take_the_forced_lock() {
    let read = start_locked_compositor();
    let log = new_log();
    let hooks = Hooks {
        on_registration: Some(Box::new(|_, registration| {
            registration.features.lock_screen = false
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    // The forced lock stays the compositor's (a locker client takes it,
    // fleet Desktop); the shell is not told it holds it.
    assert_eq!(log.borrow().snapshot_of(0).lock, LockState::Unlocked);
    teardown();
    assert_eq!(watchdog_messages(read), "");
}

#[test]
fn the_shells_lock_reaches_the_watchdog() {
    use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
    use hyperwm_utils::memory::make_unique;

    G_COMPOSITOR.set(make_unique(Compositor::new(true)));
    let (read, write) = rustix::pipe::pipe().expect("pipe");
    assert!(
        G_COMPOSITOR
            .pin()
            .set_watchdog_fd(std::os::fd::IntoRawFd::into_raw_fd(write))
    );
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());
    let host = log.borrow().host();

    assert_eq!(host.lock(), Ok(()));
    // Locking again is no new lock.
    assert_eq!(host.lock(), Ok(()));
    assert_eq!(host.unlock(), Ok(()));
    teardown();
    assert_eq!(watchdog_messages(read), "lock\nunlock\n");
}

#[test]
fn the_event_dispatcher_reaches_the_shell() {
    // Actions::event posts `custom>>DATA` on the event socket; the embedded
    // shell, which reads no socket, gets it as Event::Custom (crates/embed,
    // `Event::Custom`).
    register_builtins(&registry());
    let log = new_log();
    start_shell(factory(&log, Hooks::default()), default_policy());

    assert!(registry().dispatch("event", "wallpaper next").success);
    let host = log.borrow().host();
    assert_eq!(
        host.dispatch("event", "from the shell"),
        Ok(DispatchOutcome::new())
    );

    assert_eq!(
        log.borrow().events_of(0),
        vec![
            Event::Custom {
                name: "custom".into(),
                args: vec![CustomArg::String("wallpaper next".into())]
            },
            Event::Custom {
                name: "custom".into(),
                args: vec![CustomArg::String("from the shell".into())]
            },
        ]
    );
    teardown();
}
