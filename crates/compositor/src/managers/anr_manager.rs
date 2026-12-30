// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The "application not responding" dialog is `hyperwm-dialog` through
// AsyncDialogBox (HyperTK provides the program).
//
// `AnrManager::create()` builds the manager with `make_unique_cyclic`, since it captures `this`; `AnrManager::default()` is a manager whose creation returned early (no `hyperwm-dialog`, inactive), which contract stubs and tests of other units use.
// The two listeners are members of the manager (not function statics registered once per process), so a manager built again after a restart listens with its own `this`.
// The dialog's promise captures a `Wp` of the data (`self_`, set by `make_shared_cyclic`) instead of a raw `this`.
// Killing the dialog's process goes through rustix and skips a pid that is not positive (kill(0) or kill(-1) would signal process groups).

use std::rc::Rc;
use std::time::Duration;

use hyperwm_utils::global;
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use rustix::process::{Pid, Signal, kill_process};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window_backend::BackendClientId;
use crate::event::event_bus::bus;
use crate::helpers::async_dialog_box::AsyncDialogBox;
use crate::helpers::fs::fs_utils;
use crate::i18n::engine::{I18nKeys, i18n_engine};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::workspace::query::query::selector;

const TIMER_TIMEOUT: Duration = Duration::from_millis(1500);

/// The anr window data.
pub struct AnrWindowData {
    pub window: WindowWp,
    pub pong: ListenerHandle,
    pub destroy: ListenerHandle,
}

/// The anr data.
pub struct AnrData {
    /// The data itself (the `this` of the dialog's promise).
    self_: Mut<Wp<AnrData>>,
    pub client_id: BackendClientId,
    pub pid: i32,
    pub windows: Mut<Vec<AnrWindowData>>,
    pub missed_responses: Mut<i32>,

    pub dialog_said_wait: Mut<bool>,
    pub dialog_box: Mut<Sp<AsyncDialogBox>>,
}

impl Object for AnrData {
    /// Releases the resources of the object.
    fn destructor(&self) {
        if self.dialog_box.valid() && self.dialog_box.pin().is_running() {
            self.kill_dialog();
        }
    }
}
hyperwm_utils::impl_castable!(AnrData);

impl AnrData {
    /// Creates the data of a window; built with `make_shared_cyclic`.
    pub fn new(this: &Wp<AnrData>, p_window: &WindowSp) -> AnrData {
        AnrData {
            self_: Mut::new(this.clone()),
            client_id: p_window.backend().client_id(),
            pid: p_window.backend().pid(),
            windows: Mut::new(Vec::new()),
            missed_responses: Mut::new(0),
            dialog_said_wait: Mut::new(false),
            dialog_box: Mut::new(Sp::null()),
        }
    }

    pub fn run_dialog(&self, app_name: &str, app_class: &str, dialog_wm_pid: i32) {
        if self.dialog_box.valid() && self.dialog_box.pin().is_running() {
            self.kill_dialog();
        }

        let engine = i18n_engine();
        let no_vars = Default::default();
        let option_terminate_str = engine.localize(I18nKeys::AnrOptionTerminate, &no_vars);
        let option_wait_str = engine.localize(I18nKeys::AnrOptionWait, &no_vars);
        let options = vec![option_terminate_str.clone(), option_wait_str.clone()];
        let class_str = if app_class.is_empty() {
            engine.localize(I18nKeys::AnrPropUnknown, &no_vars)
        } else {
            app_class.to_string()
        };
        let title_str = if app_name.is_empty() {
            engine.localize(I18nKeys::AnrPropUnknown, &no_vars)
        } else {
            app_name.to_string()
        };
        let description_str = engine.localize(
            I18nKeys::AnrContent,
            &[
                ("title".to_string(), title_str),
                ("class".to_string(), class_str),
            ]
            .into_iter()
            .collect(),
        );

        self.dialog_box.set(AsyncDialogBox::create(
            &engine.localize(I18nKeys::AnrTitle, &no_vars),
            &description_str,
            options,
        ));

        for w in window_state().windows() {
            if !w.mapped() {
                continue;
            }

            if !self.fits_window(&w) {
                continue;
            }

            let ws = w.workspace.get();
            if ws.valid() {
                self.dialog_box
                    .pin()
                    .set_exec_rule(format!("workspace {} silent", selector(&*ws)));
            }

            break;
        }

        let this = self.self_.get();
        let promise = self.dialog_box.pin().open();
        // a dialog that failed to open gives a null promise
        if !promise.valid() {
            log!(Err, "AnrData::run_dialog: error spawning dialog");
            return;
        }
        promise.then(move |r| {
            if r.has_error() {
                log!(Err, "AnrData::run_dialog: error spawning dialog");
                return;
            }

            let result = r.result();

            if result.starts_with(&option_terminate_str) {
                if let Some(pid) = Pid::from_raw(dialog_wm_pid) {
                    let _ = kill_process(pid, Signal::KILL);
                }
            } else if result.starts_with(&option_wait_str) {
                if let Some(this) = this.try_pin() {
                    this.dialog_said_wait.set(true);
                }
            } else {
                log!(
                    Err,
                    "AnrData::run_dialog: lambda: unrecognized result: {}",
                    result
                );
            }
        });
    }

    /// Whether running.
    pub fn is_running(&self) -> bool {
        self.dialog_box.valid() && self.dialog_box.pin().is_running()
    }

    pub fn kill_dialog(&self) {
        if !self.dialog_box.valid() {
            return;
        }

        self.dialog_box.pin().kill();
        self.dialog_box.reset();
    }

    pub fn fits_window(&self, p_window: &WindowSp) -> bool {
        p_window.valid() && p_window.backend().client_id() == self.client_id
    }

    pub fn ping(&self) {
        let windows: Vec<WindowWp> = self
            .windows
            .borrow()
            .iter()
            .map(|d| d.window.clone())
            .collect();
        for window in windows {
            let window = window.lock();
            if !window.valid() || !window.backend().valid() || !window.mapped() {
                continue;
            }

            window.backend().ping();
            return;
        }
    }
}

/// The listeners of the manager.
#[derive(Default)]
struct AnrManagerListeners {
    open: ListenerHandle,
    close: ListenerHandle,
}

/// The anr manager.
#[derive(Default)]
pub struct AnrManager {
    active: Mut<bool>,
    timer: Mut<Sp<EventLoopTimer>>,
    data: Mut<Vec<Sp<AnrData>>>,
    listeners: Mut<AnrManagerListeners>,
}

impl Object for AnrManager {}
hyperwm_utils::impl_castable!(AnrManager);

impl AnrManager {
    pub fn create() -> Up<AnrManager> {
        make_unique_cyclic(|this: &Wp<AnrManager>| {
            let s = AnrManager::default();

            if !fs_utils::executable_exists_in_path("hyperwm-dialog") {
                log!(
                    Err,
                    "hyperwm-dialog missing from PATH, cannot start AnrManager"
                );
                return s;
            }

            let t = this.clone();
            s.timer.set(make_shared(EventLoopTimer::new(
                Some(TIMER_TIMEOUT),
                Rc::new(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.on_tick();
                    }
                }),
            )));
            G_EVENT_LOOP_MANAGER.pin().add_timer(s.timer.get());

            s.active.set(true);

            let t = this.clone();
            s.listeners.borrow_mut().open =
                bus().events.window.open.listen(move |window: &WindowSp| {
                    let this = t.pin();
                    for d in this.data.snapshot() {
                        // Window is ANR dialog
                        if d.is_running() && d.dialog_box.pin().get_pid() == window.backend().pid()
                        {
                            return;
                        }
                    }

                    let mut data = this.data_for_window(window);
                    if !data.valid() {
                        data = make_shared_cyclic(|d| AnrData::new(d, window));
                        this.data.push(data.clone());
                    }

                    let client_id = data.client_id;
                    let tp = t.clone();
                    let td = t.clone();
                    data.windows.push(AnrWindowData {
                        window: window.downgrade(),
                        pong: window.backend().events().pong.listen(move |_| {
                            if let Some(this) = tp.try_pin() {
                                this.on_response_client(client_id);
                            }
                        }),
                        destroy: window.events.destroy.listen(move |_| {
                            let Some(this) = td.try_pin() else {
                                return;
                            };
                            let data = this.data_for_client(client_id);
                            if !data.valid() {
                                return;
                            }

                            data.windows.erase_if(|d| !d.window.valid());
                            if data.windows.is_empty() {
                                this.data.erase_if(|d| *d == data);
                            }
                        }),
                    });
                });

            let t = this.clone();
            s.listeners.borrow_mut().close =
                bus().events.window.close.listen(move |window: &WindowSp| {
                    let this = t.pin();
                    let data = this.data_for_window(window);
                    if !data.valid() {
                        return;
                    }

                    // Kill the dialog and act as if we got a pong. If this client has more
                    // windows, the dialog can reappear after they miss enough pings again.
                    data.kill_dialog();
                    data.missed_responses.set(0);
                    data.dialog_said_wait.set(false);
                    data.windows
                        .erase_if(|d| !d.window.valid() || d.window == *window);

                    if data.windows.is_empty() {
                        this.data.erase_if(|d| *d == data);
                    }
                });

            s.timer.pin().update_timeout(Some(TIMER_TIMEOUT));

            s
        })
    }

    fn on_tick(&self) {
        let penableanr = ConfigValue::<i64>::new("misc:enable_anr_dialog");
        let panrthreshold = ConfigValue::<i64>::new("misc:anr_missed_pings");

        if penableanr.get() == 0 {
            self.timer.pin().update_timeout(Some(TIMER_TIMEOUT * 10));
            return;
        }

        for data in self.data.snapshot() {
            let mut first_window = WindowSp::null();
            let mut count = 0;
            for w in window_state().windows() {
                if !w.mapped() {
                    continue;
                }

                if !data.fits_window(&w) {
                    continue;
                }

                // HyperWM: a client whose windows are all in the background (possibly frozen) is not pinged nor reported (docs/BACKGROUND.md section 3.10).
                if crate::home::hidden_state::window_in_background(&w) {
                    continue;
                }

                count += 1;
                if !first_window.valid() {
                    first_window = w;
                }
            }

            if count == 0 {
                continue;
            }

            if i64::from(data.missed_responses.get()) >= panrthreshold.get() {
                if !data.is_running() && !data.dialog_said_wait.get() {
                    data.run_dialog(
                        &first_window.metadata().title(),
                        &first_window.metadata().app_id(),
                        data.pid,
                    );

                    for w in window_state().windows() {
                        if !w.mapped() {
                            continue;
                        }

                        if !data.fits_window(&w) {
                            continue;
                        }

                        w.presentation().set_not_responding(true);
                    }
                }
            } else if data.is_running() {
                data.kill_dialog();
            }

            if data.missed_responses.get() == 0 {
                data.dialog_said_wait.set(false);
            }

            data.missed_responses.set(data.missed_responses.get() + 1);

            data.ping();
        }

        self.timer.pin().update_timeout(Some(TIMER_TIMEOUT));
    }

    pub fn on_response_client(&self, client_id: BackendClientId) {
        let data = self.data_for_client(client_id);

        if !data.valid() {
            return;
        }

        self.on_response(&data);
    }

    fn on_response(&self, data: &Sp<AnrData>) {
        data.missed_responses.set(0);
        if data.is_running() {
            data.kill_dialog();
        }
    }

    /// Whether not responding.
    pub fn is_not_responding(&self, p_window: &WindowSp) -> bool {
        let data = self.data_for_window(p_window);

        if !data.valid() {
            return false;
        }

        self.is_not_responding_data(&data)
    }

    /// Whether not responding data.
    fn is_not_responding_data(&self, data: &Sp<AnrData>) -> bool {
        let panrthreshold = ConfigValue::<i64>::new("misc:anr_missed_pings");
        i64::from(data.missed_responses.get()) > panrthreshold.get()
    }

    fn data_for_window(&self, p_window: &WindowSp) -> Sp<AnrData> {
        if p_window.valid() {
            self.data_for_client(p_window.backend().client_id())
        } else {
            Sp::null()
        }
    }

    fn data_for_client(&self, client_id: BackendClientId) -> Sp<AnrData> {
        self.data
            .find(|d| d.client_id == client_id)
            .unwrap_or_else(Sp::null)
    }

    /// Whether the manager runs.
    pub fn active(&self) -> bool {
        self.active.get()
    }

    /// The clients the manager follows, for tests and
    /// introspection.
    pub fn data(&self) -> Vec<Sp<AnrData>> {
        self.data.snapshot()
    }

    /// The manager's timer (null while inactive).
    pub fn timer(&self) -> Sp<EventLoopTimer> {
        self.timer.get()
    }
}

global!(
    pub static G_ANR_MANAGER: AnrManager
);
