// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `fallback_state()` returns an `Sp` to a thread-local keeper created on first use; the teardown's `reset_fallback_state()` drops it.
// The listeners, the timer and the deferred calls capture the keeper as a `Wp` (`make_shared_cyclic`); a deferred call after the keeper is gone does nothing.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::backend::backend::BackendType;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::compositor::G_COMPOSITOR;
use crate::desktop::desktop_types::MonitorSp;
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The name of the fallback output.
pub const FALLBACK_OUTPUT_NAME: &str = "FALLBACK";

/// `READY_TIMEOUT_TO_UNSAFE_MS`.
const READY_TIMEOUT_TO_UNSAFE_MS: u64 = 2000;

/// The listeners of the keeper.
#[derive(Default)]
struct FallbackStateKeeperListeners {
    new_mon: ListenerHandle,
    monitor_removed: ListenerHandle,
    monitor_added: ListenerHandle,
    start: ListenerHandle,
    ready: ListenerHandle,
}

/// Keeps the fallback output and its state.
pub struct FallbackStateKeeper {
    self_: Wp<FallbackStateKeeper>,

    fallback_output: Mut<MonitorSp>,
    fallback_active: Mut<bool>,

    launch_timer: Mut<Sp<EventLoopTimer>>,

    fallback_state_update_deferred: Mut<bool>,

    listeners: Mut<FallbackStateKeeperListeners>,
}

impl Object for FallbackStateKeeper {}
hyperwm_utils::impl_castable!(FallbackStateKeeper);

impl FallbackStateKeeper {
    /// Creates the keeper.
    pub fn new(this: &Wp<FallbackStateKeeper>) -> FallbackStateKeeper {
        let s = FallbackStateKeeper {
            self_: this.clone(),
            fallback_output: Mut::new(Sp::null()),
            fallback_active: Mut::new(false),
            launch_timer: Mut::new(Sp::null()),
            fallback_state_update_deferred: Mut::new(false),
            listeners: Mut::new(FallbackStateKeeperListeners::default()),
        };
        s.init_signals();
        s
    }

    /// Connects the signals.
    fn init_signals(&self) {
        let this = self.self_.clone();
        let monitor_removed = bus().events.monitor.removed.listen(move |removed| {
            let this = this.pin();
            let monitors = monitor_state().monitors();
            if monitors.len() > 1 {
                return;
            }

            if !monitors.is_empty() && monitors[0] != *removed {
                return;
            }

            if *removed == this.fallback_output.get() {
                return;
            }

            log!(
                Debug,
                "[FallbackStateKeeper] Monitor {} removed, entering fallback",
                removed.name.get()
            );

            this.set_fallback_active(true);
        });

        let this = self.self_.clone();
        let new_mon = bus().events.monitor.new_mon.listen(move |added| {
            let this = this.pin();
            if added.name.get() == "FALLBACK" {
                let existing = this.fallback_output.get();
                if existing.valid() {
                    log!(
                        Err,
                        "[FallbackStateKeeper] BUG THIS: 'FALLBACK' added but already exists"
                    );
                    existing.on_disconnect(false);
                    monitor_state().remove(&existing);
                    this.fallback_output.reset();
                }

                this.fallback_output.set(added.clone());
                added.is_unsafe_fallback.set(true);
            }
        });

        let this = self.self_.clone();
        let monitor_added = bus().events.monitor.added.listen(move |added| {
            let this = this.pin();
            if !this.fallback_active.get() {
                return;
            }

            if *added == this.fallback_output.get() {
                return;
            }

            // HyperWM: a kiosk output is no monitor of the desktop, which keeps its fallback (docs/KIOSK.md section 3)
            if crate::kiosk::kiosk_manager::is_kiosk_output(added) {
                return;
            }

            log!(
                Debug,
                "[FallbackStateKeeper] Monitor {} added, leaving fallback",
                added.name.get()
            );

            this.set_fallback_active(false);
        });

        // Add a timer for startup - if we're taking more than [timeout] to init - enter fallback so that everything else
        // can run properly

        let this = self.self_.clone();
        let ready = bus().events.ready.listen(move |_| {
            let keeper = this.pin();
            let timer_this = this.clone();
            keeper.launch_timer.set(make_shared(EventLoopTimer::new(
                Some(Duration::from_millis(READY_TIMEOUT_TO_UNSAFE_MS)),
                Rc::new(move |_self| {
                    let Some(this) = timer_this.try_pin() else {
                        return;
                    };
                    let monitors = monitor_state().monitors();
                    if !monitors.is_empty()
                        && (monitors.len() > 1 || monitors[0] != this.fallback_output.get())
                    {
                        log!(
                            Warn,
                            "[FallbackStateKeeper] Launch timeout of {}ms exceeded, but we have monitors?!",
                            READY_TIMEOUT_TO_UNSAFE_MS
                        );
                        this.launch_timer.reset();
                        return;
                    }

                    log!(
                        Warn,
                        "[FallbackStateKeeper] Launch timeout of {}ms exceeded, entering fallback state.",
                        READY_TIMEOUT_TO_UNSAFE_MS
                    );
                    this.set_fallback_active(true);
                    this.launch_timer.reset();
                }),
            )));

            G_EVENT_LOOP_MANAGER.pin().add_timer(keeper.launch_timer.get());
        });

        let this = self.self_.clone();
        let start = bus().events.start.listen(move |_| {
            let keeper = this.pin();
            log!(
                Warn,
                "[FallbackStateKeeper] Start fired, removing fallback timer"
            );

            G_EVENT_LOOP_MANAGER
                .pin()
                .remove_timer(keeper.launch_timer.get());
            keeper.launch_timer.reset();

            let later = this.clone();
            G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                if let Some(this) = later.try_pin() {
                    this.set_fallback_active(false);
                }
            });
        });

        let mut l = self.listeners.borrow_mut(); // leaf
        l.monitor_removed = monitor_removed;
        l.new_mon = new_mon;
        l.monitor_added = monitor_added;
        l.ready = ready;
        l.start = start;
    }

    /// Creates the fallback output.
    fn init_output(&self) {
        let mut headless = None;
        for impl_ in G_COMPOSITOR.pin().backend.get().get_implementations() {
            if impl_.type_() == BackendType::Headless {
                headless = Some(impl_);
                break;
            }
        }

        let Some(headless) = headless else {
            log!(
                Warn,
                "[FallbackStateKeeper] No headless in prepareFallbackOutput?!"
            );
            return;
        };

        if !headless.create_output(FALLBACK_OUTPUT_NAME) {
            log!(
                Err,
                "[FallbackStateKeeper] Failed to create the fallback output?!"
            );
        }
    }

    /// Sets whether the fallback is active.
    fn set_fallback_active(&self, enabled: bool) {
        if enabled == self.fallback_active.get() {
            return;
        }

        self.fallback_active.set(enabled);

        if self.fallback_state_update_deferred.get() {
            return;
        }

        let this = self.self_.clone();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let Some(this) = this.try_pin() else {
                return;
            };
            this.fallback_state_update_deferred.set(false);

            // edge case, dk if possible.
            if this.fallback_active.get() == this.fallback_output.get().valid() {
                return;
            }

            if this.fallback_active.get() {
                this.init_output();
            } else {
                let output = this.fallback_output.get();
                if output.valid() {
                    output.on_disconnect(false);
                    output.output.get().destroy();
                    this.fallback_output.reset();
                }
            }
        });

        self.fallback_state_update_deferred.set(true);
    }

    /// The fallback output.
    pub fn fallback_output(&self) -> MonitorSp {
        self.fallback_output.get()
    }
}

thread_local! {
    static FALLBACK_STATE: RefCell<Sp<FallbackStateKeeper>> = const { RefCell::new(Sp::null()) };
}

/// The fallback keeper, created on first use.
pub fn fallback_state() -> Sp<FallbackStateKeeper> {
    FALLBACK_STATE.with(|s| {
        let existing = s.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let state = make_shared_cyclic(FallbackStateKeeper::new);
        *s.borrow_mut() = state.clone();
        state
    })
}

/// Drops the keeper (the teardown).
pub fn reset_fallback_state() {
    let old = FALLBACK_STATE.with(|s| std::mem::take(&mut *s.borrow_mut()));
    drop(old);
}
