// HyperWM test (unit embed): panic isolation of the
// embedded shell (docs/ARCHITECTURE.md, section 2; crates/embed, "Isolation").
// A test shell panics on purpose; the compositor keeps running, drops the
// shell's parts, restarts it with a snapshot that counts the restarts, keeps
// the session lock, and gives up after the restart policy's limit.
//
// Expected values come from the embedding contract's documentation
// (`Snapshot::restarts`, `RestartPolicy`, `LockState::Locked::owner_gone`)
// and docs/SKELETON.md section 4.11, never from running the code under test.

mod embed_support;

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use embed_support::{Hooks, default_policy, factory, new_log};
use hyperwm_compositor::config::dispatchers::registry::registry;
use hyperwm_compositor::embed::isolation::{call_shell, in_shell_call};
use hyperwm_compositor::embed::registration::{
    G_EMBED_MANAGER, lock_state, restart_after_panic, shell_active, start_shell, stop_shell,
};
use hyperwm_compositor::event::event_bus::{bus, reset_bus};
use hyperwm_embed::lock::{LockOwner, LockState};
use hyperwm_embed::{DispatchOutcome, Event, RestartPolicy};

fn teardown() {
    stop_shell();
    reset_bus();
}

fn restarts() -> u32 {
    G_EMBED_MANAGER.pin().restarts()
}

/// A hook that panics on `ConfigReloaded` in every instance.
fn panic_on_reload() -> Hooks {
    Hooks {
        on_event: Some(Box::new(|id, _, event| {
            if *event == Event::ConfigReloaded {
                panic!("test shell {id} panics on purpose");
            }
        })),
        ..Default::default()
    }
}

#[test]
fn panic_in_an_event_restarts_the_shell() {
    let log = new_log();
    start_shell(factory(&log, panic_on_reload()), default_policy());

    // The emission returns: the compositor keeps running.
    bus().events.config.reloaded.emit(());

    assert!(shell_active());
    assert_eq!(restarts(), 1);
    {
        let log = log.borrow();
        assert_eq!(
            log.entries,
            vec![
                "created 0",
                "registered 0",
                "event 0 begin",
                "dropped 0",
                "created 1",
                "registered 1"
            ]
        );
        assert_eq!(log.snapshot_of(0).restarts, 0);
        assert_eq!(log.snapshot_of(1).restarts, 1);
    }

    // The new shell receives events.
    bus().events.keybinds.submap.emit("resize".to_string());
    assert_eq!(
        log.borrow().events_of(1),
        vec![Event::Submap("resize".into())]
    );
    teardown();
}

#[test]
fn the_lock_holds_across_a_restart() {
    let log = new_log();
    let hooks = Hooks {
        on_registered: Some(Box::new(|id, host, snapshot| {
            if id == 0 {
                host.lock().expect("locked");
            } else {
                // The restarted shell finds the session locked by the shell,
                // with the compositor's own locked screen standing in.
                assert_eq!(
                    snapshot.lock,
                    LockState::Locked {
                        owner: LockOwner::Shell,
                        owner_gone: true
                    }
                );
            }
        })),
        on_event: Some(Box::new(|id, _, event| {
            if id == 0 && *event == Event::ConfigReloaded {
                panic!("test shell panics while the session is locked");
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());
    let locked = LockState::Locked {
        owner: LockOwner::Shell,
        owner_gone: false,
    };
    assert_eq!(lock_state(), locked);

    bus().events.config.reloaded.emit(());

    assert_eq!(restarts(), 1);
    assert_eq!(
        lock_state(),
        LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true
        }
    );
    assert_eq!(
        log.borrow().snapshot_of(1).lock,
        LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true
        }
    );

    // The new shell draws its lock screen again by taking the lock.
    let host = log.borrow().host();
    assert_eq!(host.lock(), Ok(()));
    assert_eq!(lock_state(), locked);
    assert_eq!(log.borrow().events_of(1), vec![Event::LockChanged(locked)]);
    teardown();
}

#[test]
fn the_restart_policy_ends_restarts() {
    let log = new_log();
    start_shell(
        factory(&log, panic_on_reload()),
        RestartPolicy::new(2, Duration::from_secs(3600)),
    );

    bus().events.config.reloaded.emit(());
    assert!(shell_active());
    assert_eq!(restarts(), 1);
    bus().events.config.reloaded.emit(());
    assert!(shell_active());
    assert_eq!(restarts(), 2);

    // One more panic than the policy allows: the shell stays down and the
    // compositor runs on its own.
    bus().events.config.reloaded.emit(());
    assert!(!shell_active());
    assert_eq!(restarts(), 2);
    assert_eq!(log.borrow().created(), 3);
    assert!(call_shell(|_| ()).is_none());

    // Later events reach nobody, and nothing is created any more.
    bus().events.config.reloaded.emit(());
    assert_eq!(log.borrow().created(), 3);
    teardown();
}

#[test]
fn a_shell_dispatcher_panic_restarts_the_shell() {
    let log = new_log();
    let hooks = Hooks {
        on_registered: Some(Box::new(|id, host, _| {
            host.register_dispatcher(
                "shellcrash",
                Rc::new(move |arg: &str| {
                    if arg == "now" {
                        panic!("dispatcher of shell {id} panics on purpose");
                    }
                    Ok(DispatchOutcome::new())
                }),
            )
            .expect("registered");
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    // A bind or hyperctl would call it through the registry.
    assert!(registry().dispatch("shellcrash", "later").success);
    let result = registry().dispatch("shellcrash", "now");
    assert!(!result.success);
    assert!(!result.error.is_empty());

    // Restarted; the old shell's dispatcher went with it and the new one
    // registered its own.
    assert_eq!(restarts(), 1);
    assert!(shell_active());
    assert_eq!(log.borrow().created(), 2);
    assert!(registry().contains("shellcrash"));
    assert!(registry().dispatch("shellcrash", "later").success);
    teardown();
}

#[test]
fn a_panic_in_the_shells_own_dispatch_restarts_after_the_call() {
    let log = new_log();
    let hooks = Hooks {
        on_registered: Some(Box::new(|id, host, _| {
            if id == 0 {
                host.register_dispatcher(
                    "shellcrash",
                    Rc::new(|_: &str| panic!("nested panic on purpose")),
                )
                .expect("registered");
            }
        })),
        on_event: Some(Box::new(|id, host, event| {
            if id == 0 && *event == Event::ConfigReloaded {
                // The shell runs its own dispatcher; the panic is caught
                // inside the call, which goes on.
                assert!(host.dispatch("shellcrash", "").is_err());
                assert!(in_shell_call());
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    bus().events.config.reloaded.emit(());

    assert_eq!(restarts(), 1);
    assert_eq!(
        log.borrow().entries,
        vec![
            "created 0",
            "registered 0",
            "event 0 begin",
            "event 0 end",
            "dropped 0",
            "created 1",
            "registered 1"
        ]
    );
    // Instance 1 did not register it.
    assert!(!registry().contains("shellcrash"));
    teardown();
}

#[test]
fn a_panic_while_registering_restarts_the_shell() {
    let log = new_log();
    let hooks = Hooks {
        on_registered: Some(Box::new(|id, _, _| {
            if id < 2 {
                panic!("registration of shell {id} panics on purpose");
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    assert!(shell_active());
    assert_eq!(restarts(), 2);
    assert_eq!(log.borrow().snapshot_of(2).restarts, 2);
    teardown();
}

#[test]
fn a_panicking_factory_counts_as_a_panic() {
    let log = new_log();
    let hooks = Hooks {
        on_create: Some(Box::new(|id| {
            if id == 0 {
                panic!("factory panics on purpose");
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    assert!(shell_active());
    assert_eq!(restarts(), 1);
    assert_eq!(
        log.borrow().entries,
        vec!["created 0", "created 1", "registered 1"]
    );
    teardown();
}

#[test]
fn a_shell_that_always_panics_stays_down() {
    let created = Rc::new(Cell::new(0u32));
    let counter = created.clone();
    let log = new_log();
    let hooks = Hooks {
        on_registered: Some(Box::new(move |_, _, _| {
            counter.set(counter.get() + 1);
            panic!("every registration panics");
        })),
        ..Default::default()
    };
    start_shell(
        factory(&log, hooks),
        RestartPolicy::new(3, Duration::from_secs(3600)),
    );

    // The first object and three restarts, then down; no recursion.
    assert_eq!(created.get(), 4);
    assert_eq!(restarts(), 3);
    assert!(!shell_active());
    teardown();
}

#[test]
fn queued_events_are_dropped_by_a_restart() {
    let log = new_log();
    let hooks = Hooks {
        on_event: Some(Box::new(|id, _, event| {
            if id == 0 && *event == Event::ConfigReloaded {
                // Raised during the call, then the call panics: the restarted
                // shell gets a snapshot instead of these stale events.
                bus().events.keybinds.submap.emit("stale".to_string());
                panic!("panics with a queued event");
            }
        })),
        ..Default::default()
    };
    start_shell(factory(&log, hooks), default_policy());

    bus().events.config.reloaded.emit(());
    assert_eq!(restarts(), 1);
    assert_eq!(log.borrow().events_of(1), Vec::<Event>::new());
    teardown();
}

#[test]
fn restart_after_panic_without_a_shell_is_harmless() {
    // No manager: nothing happens.
    restart_after_panic();
    assert!(!shell_active());
    assert!(call_shell(|_| ()).is_none());
    assert!(!in_shell_call());
}

/// Records, when a shell object is dropped, whether the dispatcher
/// `partsfirst` was still registered (`Some(true)`: the object went before
/// its parts).
fn parts_first_hooks(seen: &Rc<Cell<Option<bool>>>, panic_in: Option<usize>) -> Hooks {
    let seen = seen.clone();
    Hooks {
        on_registered: Some(Box::new(|_, host, _| {
            host.register_dispatcher("partsfirst", Rc::new(|_: &str| Ok(DispatchOutcome::new())))
                .expect("registered");
        })),
        on_event: Some(Box::new(move |id, _, event| {
            if Some(id) == panic_in && *event == Event::ConfigReloaded {
                panic!("shell {id} panics on purpose");
            }
        })),
        on_drop: Some(Box::new(move |_| {
            if seen.get().is_none() {
                seen.set(Some(registry().contains("partsfirst")));
            }
        })),
        ..Default::default()
    }
}

#[test]
fn a_panicked_shells_parts_go_before_the_object() {
    // hyperwm-embed, "Isolation": the host drops what the shell registered,
    // then the shell object.
    let seen = Rc::new(Cell::new(None));
    let log = new_log();
    start_shell(
        factory(&log, parts_first_hooks(&seen, Some(0))),
        default_policy(),
    );
    assert!(registry().contains("partsfirst"));

    bus().events.config.reloaded.emit(());

    assert_eq!(restarts(), 1);
    assert_eq!(seen.get(), Some(false));
    // The restarted shell registered its dispatcher again.
    assert!(registry().contains("partsfirst"));
    teardown();
}

#[test]
fn a_stopped_shells_parts_go_before_the_object() {
    let seen = Rc::new(Cell::new(None));
    let log = new_log();
    start_shell(
        factory(&log, parts_first_hooks(&seen, None)),
        default_policy(),
    );

    stop_shell();

    assert_eq!(seen.get(), Some(false));
    assert_eq!(
        log.borrow().entries,
        vec!["created 0", "registered 0", "unregistering 0", "dropped 0"]
    );
    assert!(!registry().contains("partsfirst"));
    assert!(!G_EMBED_MANAGER.valid());
    reset_bus();
}

/// A value whose `Drop` panics, captured by a shell dispatcher.
struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("a shell dispatcher's captured state panics while dropped");
    }
}

/// Instance 0 registers a dispatcher whose closure panics when dropped and
/// panics on `ConfigReloaded` when `panic_on_reload` is set.
fn panicking_drop_hooks(panic_on_reload: bool) -> Hooks {
    Hooks {
        on_registered: Some(Box::new(|id, host, _| {
            if id == 0 {
                let state = PanicOnDrop;
                host.register_dispatcher(
                    "dropcrash",
                    Rc::new(move |_: &str| {
                        let _ = &state;
                        Ok(DispatchOutcome::new())
                    }),
                )
                .expect("registered");
            }
        })),
        on_event: Some(Box::new(move |id, _, event| {
            if panic_on_reload && id == 0 && *event == Event::ConfigReloaded {
                panic!("shell {id} panics on purpose");
            }
        })),
        ..Default::default()
    }
}

#[test]
fn a_panicking_dispatcher_drop_during_a_restart_is_isolated() {
    // Dropping a shell dispatcher runs shell code: its panic must not reach
    // the compositor (crates/embed, "Threads and calls").
    let log = new_log();
    start_shell(factory(&log, panicking_drop_hooks(true)), default_policy());
    assert!(registry().dispatch("dropcrash", "").success);

    bus().events.config.reloaded.emit(());

    assert_eq!(restarts(), 1);
    assert!(shell_active());
    assert!(!registry().contains("dropcrash"));
    assert!(!in_shell_call());
    assert_eq!(log.borrow().snapshot_of(1).restarts, 1);
    teardown();
}

#[test]
fn a_panicking_dispatcher_drop_at_shutdown_is_isolated() {
    let log = new_log();
    start_shell(factory(&log, panicking_drop_hooks(false)), default_policy());
    assert!(registry().contains("dropcrash"));

    stop_shell();

    assert!(!G_EMBED_MANAGER.valid());
    assert!(!registry().contains("dropcrash"));
    assert_eq!(
        log.borrow().entries.last().map(String::as_str),
        Some("dropped 0")
    );
    reset_bus();
}

#[test]
fn the_shell_chooses_its_restart_policy() {
    // Registration::restart_policy replaces the compositor's policy (here
    // the default of five restarts within a minute): one restart allowed.
    let log = new_log();
    let mut hooks = panic_on_reload();
    hooks.on_registration = Some(Box::new(|_, registration| {
        registration.restart_policy = Some(RestartPolicy::new(1, Duration::from_secs(3600)));
    }));
    start_shell(factory(&log, hooks), default_policy());

    bus().events.config.reloaded.emit(());
    assert!(shell_active());
    assert_eq!(restarts(), 1);

    bus().events.config.reloaded.emit(());
    assert!(!shell_active());
    assert_eq!(restarts(), 1);
    assert_eq!(log.borrow().created(), 2);
    teardown();
}

#[test]
fn without_a_choice_the_compositors_policy_holds() {
    let log = new_log();
    start_shell(
        factory(&log, panic_on_reload()),
        RestartPolicy::new(1, Duration::from_secs(3600)),
    );

    bus().events.config.reloaded.emit(());
    assert_eq!(restarts(), 1);
    bus().events.config.reloaded.emit(());
    assert!(!shell_active());
    teardown();
}

#[test]
fn a_panicking_factory_drop_at_shutdown_is_isolated() {
    // The factory is the embedding binary's code: what it captured drops as
    // shell code when the compositor stops the shell.
    let log = new_log();
    let inner = factory(&log, Hooks::default());
    let guard = PanicOnDrop;
    let outer: hyperwm_embed::ShellFactory = Rc::new(move || {
        let _ = &guard;
        inner()
    });
    start_shell(outer, default_policy());
    assert!(shell_active());

    stop_shell();

    assert!(!G_EMBED_MANAGER.valid());
    assert!(!in_shell_call());
    assert_eq!(
        log.borrow().entries,
        vec!["created 0", "registered 0", "unregistering 0", "dropped 0"]
    );
    reset_bus();
}
