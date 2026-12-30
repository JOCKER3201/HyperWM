// HyperWM: the kiosk outputs and the separation
// queries (docs/KIOSK.md section 3). BSD-3-Clause, as the rest of the
// compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md section
// "Kiosk". The architect wrote the queries' signatures with the answers of
// "no kiosk output" (every output belongs to the desktop), so that the units
// that leave kiosk outputs and windows out (capture, ipc, embed-render,
// overview-render, render-core) call them from the start; unit kiosk writes
// the bodies and the call sites in code no unit of the fleet owns (focus,
// the cursor's layout, the layouts, foreign-toplevel, the global filter).
//
// What makes an output a kiosk output is its rule (`kiosk` in the `monitors`
// list, applied to the monitor: `Monitor::active_monitor_rule`), the same way
// a mirror is a mirror by its rule. The manager keeps what such an output
// has besides: its hidden workspace, its socket with the clients that came
// through it, the program `kiosk_exec` keeps running and the window that
// shows on it.
//
// The desktop does not know a kiosk output: `MonitorStateTracker::monitors()`
// leaves it out, as it leaves out mirrors (`all_monitors()` keeps it, so
// that the output's modes, the output management and the renderer reach it);
// the pointer's layout, the focus, the workspaces, the dispatchers, the
// overview and the shell therefore never see it. Its workspace is not in the
// workspace state either.

use std::path::{Path, PathBuf};

use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Global};

use crate::compositor::G_COMPOSITOR;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowSp, WindowWp, WorkspaceSp};
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::protocols::core::output::proto_outputs;
use crate::protocols::wayland_protocol::IWaylandProtocol as _;
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::workspace::regular_workspace::RegularWorkspace;

use super::exec::{Exec, KioskTiming, default_runtime_dir};
use super::socket::{KioskSocket, socket_name};

/// Whether `monitor` is a kiosk output (the `monitors` entry's `kiosk`
/// field): the desktop, the shell and other clients do not see it.
pub fn is_kiosk_output(monitor: &MonitorSp) -> bool {
    monitor.valid() && monitor.active_monitor_rule.borrow().kiosk
}

/// Whether `window` is a kiosk window (the program's first ordinary
/// toplevel on a kiosk output): not listed, not focusable.
pub fn is_kiosk_window(window: &WindowSp) -> bool {
    if !window.valid() {
        return false;
    }
    let Some(manager) = G_KIOSK_MANAGER.try_pin() else {
        return false;
    };
    let weak = window.downgrade();
    manager.outputs.any(|o| o.window.get() == weak)
}

/// `window` closes: it is the kiosk window of its output no more.
pub fn forget_window(window: &WindowSp) {
    let Some(manager) = G_KIOSK_MANAGER.try_pin() else {
        return;
    };
    let weak = window.downgrade();
    for out in manager.outputs() {
        if out.window.get() == weak {
            out.window.set(Wp::null());
        }
    }
}

/// Whether `window` is a dialog or second window of a kiosk program (shown
/// on the desktop, without the focus on its own).
pub fn is_kiosk_secondary(window: &WindowSp) -> bool {
    if !window.valid() {
        return false;
    }
    let Some(manager) = G_KIOSK_MANAGER.try_pin() else {
        return false;
    };
    let weak = window.downgrade();
    manager.secondary.any(|w| *w == weak)
}

/// Whether `window` belongs to a kiosk program: the kiosk window itself, a
/// dialog or second window of the program, or any window of a process that
/// has a kiosk window (an X11 program whose window a `kiosk` rule sent to the
/// output). docs/BACKGROUND.md section 3.1: such programs are never sent to
/// the background, napped or frozen.
pub fn is_kiosk_program_window(window: &WindowSp) -> bool {
    if !window.valid() {
        return false;
    }
    if is_kiosk_window(window) || is_kiosk_secondary(window) {
        return true;
    }
    let Some(manager) = G_KIOSK_MANAGER.try_pin() else {
        return false;
    };
    let pid = window.backend().pid();
    pid > 0
        && manager.outputs().iter().any(|o| {
            let kiosk = o.mapped_window();
            kiosk.valid() && kiosk.backend().pid() == pid
        })
}

/// Whether `workspace` is the hidden workspace of a kiosk output.
pub fn is_kiosk_workspace(workspace: &WorkspaceSp) -> bool {
    workspace.valid() && workspace.is_kiosk()
}

/// The kiosk output whose socket `client` connected through, if any.
pub fn kiosk_output_of_client(client: &Client) -> Option<MonitorSp> {
    let manager = G_KIOSK_MANAGER.try_pin()?;
    let out = manager.output_of_client(client)?;
    let monitor = out.monitor();
    monitor.valid().then_some(monitor)
}

/// Whether `client` may see `monitor`'s `wl_output` (the display's global
/// filter): a kiosk output is visible to its own clients only.
pub fn client_sees_output(client: &Client, monitor: &MonitorSp) -> bool {
    if !is_kiosk_output(monitor) {
        return true;
    }
    kiosk_output_of_client(client).is_some_and(|own| own == *monitor)
}

/// The display's global filter for `global`: false when it is the
/// `wl_output` of a kiosk output `client` does not belong to.
pub fn client_sees_global(client: &Client, global: &Global) -> bool {
    // the global of a monitor is being created: the display asks the filter before the protocol is in the map
    if let Some(monitor) = PUBLISHING_OUTPUT.with(|p| p.borrow().clone()) {
        return client_sees_output(client, &monitor);
    }

    // Outputs are looked up through the protocol map; the globals of other protocols never match.
    let monitor = proto_outputs(|outputs| {
        outputs
            .values()
            .find(|p| p.get_global().as_ref() == Some(global))
            .map(|p| p.monitor.get().lock())
    });
    match monitor {
        Some(monitor) if monitor.valid() => client_sees_output(client, &monitor),
        _ => true,
    }
}

thread_local! {
    /// The monitor whose `wl_output` global is being created.
    static PUBLISHING_OUTPUT: std::cell::RefCell<Option<MonitorSp>> = const { std::cell::RefCell::new(None) };
}

/// Runs `create`, which makes the `wl_output` global of `monitor`: the
/// display's global filter is asked about the new global while it is made,
/// before the output protocol is in `PROTO::outputs`, and finds the monitor
/// here.
pub fn publishing_output<R>(monitor: &MonitorSp, create: impl FnOnce() -> R) -> R {
    let old = PUBLISHING_OUTPUT.with(|p| p.replace(Some(monitor.clone())));
    let result = create();
    PUBLISHING_OUTPUT.with(|p| p.replace(old));
    result
}

/// Whether a client may capture `monitor` (screen sharing and screencopy
/// do not offer kiosk outputs).
pub fn output_capturable(monitor: &MonitorSp) -> bool {
    !is_kiosk_output(monitor)
}

/// The enabled kiosk outputs, in the order they connected.
pub fn kiosk_monitors() -> Vec<MonitorSp> {
    monitor_state()
        .all_monitors()
        .into_iter()
        .filter(|m| m.enabled.get() && is_kiosk_output(m))
        .collect()
}

/// The desktop's monitors and then the kiosk outputs: every output that draws
/// (damage, frame callbacks).
pub fn monitors_with_kiosk() -> Vec<MonitorSp> {
    let mut all = monitor_state().monitors();
    all.extend(kiosk_monitors());
    all
}

/// Whether `monitor` shows nothing but black while the session is locked
/// (docs/KIOSK.md section 5): a kiosk output, unless its rule keeps it on
/// through the lock (`kiosk_over_lock`).
pub fn blank_while_locked(monitor: &MonitorSp) -> bool {
    is_kiosk_output(monitor) && !monitor.active_monitor_rule.borrow().kiosk_over_lock
}

/// Positions the kiosk outputs in a row to the right of the desktop's
/// outputs: they take no part in the desktop's layout (the pointer cannot
/// reach them) and must not overlap it. X11 clients see them in the same
/// way: after the row of the desktop's outputs in the Xwayland layout, which
/// is a packed row of the outputs (`MonitorPositionController::arrange`),
/// not the Wayland layout.
pub fn arrange_kiosk_outputs() {
    use crate::config::config_value::ConfigValue;
    use hyperwm_config::shared::types::Integer;

    let force_zero_scaling = ConfigValue::<Integer>::new("xwayland:force_zero_scaling").get() != 0;
    // the width an output takes in the Xwayland layout
    let xwayland_width = |m: &MonitorSp| {
        if force_zero_scaling {
            m.transformed_size.get().x
        } else {
            m.size.get().x
        }
    };

    let desktop = monitor_state().monitors();
    let desktop_right = desktop
        .iter()
        .map(|m| m.position.get().x + m.size.get().x)
        .fold(0.0f64, f64::max);
    let xwayland_right = desktop
        .iter()
        .map(|m| m.xwayland_position.get().x + xwayland_width(m))
        .fold(0.0f64, f64::max);
    let mut x = desktop_right;
    let mut xwayland_x = xwayland_right;
    for monitor in kiosk_monitors() {
        monitor.move_to(Vector2D::new(x, 0.0));
        // an X11 window of a kiosk program (the window rule `kiosk`) sees the output after the desktop's row
        monitor.set_xwayland_position(Vector2D::new(xwayland_x, 0.0));
        monitor.set_xwayland_scale(if force_zero_scaling {
            monitor.scale.get()
        } else {
            1.0
        });
        x += monitor.size.get().x;
        xwayland_x += xwayland_width(&monitor);
    }
}

/// The idle policy of the kiosk outputs (docs/KIOSK.md section 5): they turn
/// off and on together with the desktop's outputs: on while one of the
/// desktop's outputs is on. Called when the power of an output changes and
/// when a kiosk output connects.
pub fn follow_desktop_power() {
    let desktop = monitor_state().monitors();
    // no desktop output (a fallback only): nothing to follow
    if desktop.iter().all(|m| !m.enabled.get()) {
        return;
    }
    let on = desktop
        .iter()
        .any(|m| m.enabled.get() && m.dpms_status.get());
    for monitor in kiosk_monitors() {
        if monitor.dpms_status.get() != on {
            monitor.set_dpms(on);
        }
    }
}

/// A client that connected through a kiosk output's socket.
struct KioskClient {
    client: Client,
    _destroy: ListenerHandle,
}

/// A kiosk output.
pub struct KioskOutput {
    /// The connector's name.
    pub connector: String,
    monitor: Mut<MonitorWp>,
    workspace: Mut<WorkspaceSp>,
    /// The window that shows on the output.
    pub window: Mut<WindowWp>,
    socket: Mut<Option<KioskSocket>>,
    clients: Mut<Vec<KioskClient>>,
    /// The program `kiosk_exec` keeps running.
    pub exec: Exec,
}

impl Object for KioskOutput {}
hyperwm_utils::impl_castable!(KioskOutput);

impl KioskOutput {
    /// The output's monitor.
    pub fn monitor(&self) -> MonitorSp {
        self.monitor.get().lock()
    }

    /// The output's hidden workspace.
    pub fn workspace(&self) -> WorkspaceSp {
        self.workspace.get()
    }

    /// The socket's name (empty when the socket could not be opened).
    pub fn socket_name(&self) -> String {
        self.socket
            .borrow()
            .as_ref()
            .map(|s| s.name().to_string())
            .unwrap_or_default()
    }

    /// The socket's path.
    pub fn socket_path(&self) -> Option<PathBuf> {
        self.socket
            .borrow()
            .as_ref()
            .map(|s| s.path().to_path_buf())
    }

    /// The window on the output, if one is mapped.
    pub fn mapped_window(&self) -> WindowSp {
        let window = self.window.get().lock();
        if window.valid() && window.mapped() {
            window
        } else {
            Sp::null()
        }
    }

    /// How many clients are connected through the socket.
    pub fn client_count(&self) -> usize {
        self.clients.len()
    }

    /// The program's pid and command line, for `kiosk list`.
    pub fn exec_command(&self) -> String {
        self.exec.command()
    }
}

/// The listeners of the manager.
#[derive(Default)]
struct KioskListeners {
    added: ListenerHandle,
    pre_removed: ListenerHandle,
    state_reloaded: ListenerHandle,
    lock: ListenerHandle,
    unlock: ListenerHandle,
}

/// The kiosk outputs.
pub struct KioskManager {
    outputs: Mut<Vec<Sp<KioskOutput>>>,
    /// The dialogs and second windows of kiosk programs.
    secondary: Mut<Vec<WindowWp>>,
    runtime_dir: Mut<Option<PathBuf>>,
    timing: Mut<KioskTiming>,
    /// The session lock's events are watched (once the lock manager exists).
    lock_watched: Mut<bool>,
    listeners: Mut<KioskListeners>,
}

impl Object for KioskManager {
    fn destructor(&self) {
        // programs stop, sockets go, clients are dropped
        let outputs = self.outputs.take();
        for out in &outputs {
            teardown_output(out);
        }
    }
}
hyperwm_utils::impl_castable!(KioskManager);

impl KioskManager {
    /// The manager, following the monitors that connect and disconnect.
    pub fn create() -> Up<KioskManager> {
        make_unique_cyclic(|this: &Wp<KioskManager>| {
            let s = KioskManager {
                outputs: Mut::new(Vec::new()),
                secondary: Mut::new(Vec::new()),
                runtime_dir: Mut::new(None),
                timing: Mut::new(KioskTiming::default()),
                lock_watched: Mut::new(false),
                listeners: Mut::new(KioskListeners::default()),
            };
            let t = this.clone();
            let added = bus().events.monitor.added.listen(move |m| {
                if let Some(this) = t.try_pin() {
                    this.connect(m);
                }
            });
            let t = this.clone();
            let pre_removed = bus().events.monitor.pre_removed.listen(move |m| {
                if let Some(this) = t.try_pin() {
                    this.disconnect(m);
                }
            });
            // a soft change of a rule (`kiosk_exec`) reaches the programs
            let t = this.clone();
            let state_reloaded =
                crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr()
                    .pin()
                    .events
                    .state_reloaded
                    .listen(move |_| {
                        if let Some(this) = t.try_pin() {
                            this.refresh();
                        }
                    });
            let mut l = s.listeners.borrow_mut(); // leaf
            l.added = added;
            l.pre_removed = pre_removed;
            l.state_reloaded = state_reloaded;
            drop(l);
            s
        })
    }

    /// The delays of `kiosk_exec`'s restarts.
    pub fn timing(&self) -> KioskTiming {
        self.timing.get()
    }

    /// Changes the delays (tests use short ones).
    pub fn set_timing(&self, timing: KioskTiming) {
        self.timing.set(timing);
    }

    /// The directory of the kiosk sockets: `$XDG_RUNTIME_DIR` unless set.
    pub fn runtime_dir(&self) -> Option<PathBuf> {
        self.runtime_dir.get().or_else(default_runtime_dir)
    }

    /// Puts the kiosk sockets in `dir` (tests use a private one); outputs
    /// that connect later use it.
    pub fn set_runtime_dir(&self, dir: Option<PathBuf>) {
        self.runtime_dir.set(dir);
    }

    /// The kiosk outputs.
    pub fn outputs(&self) -> Vec<Sp<KioskOutput>> {
        self.outputs.snapshot()
    }

    /// The kiosk output of `monitor`.
    pub fn output_for_monitor(&self, monitor: &MonitorSp) -> Option<Sp<KioskOutput>> {
        let weak = monitor.downgrade();
        self.outputs
            .snapshot()
            .into_iter()
            .find(|o| o.monitor.get() == weak)
    }

    /// The kiosk output a selector names (the connector's name or
    /// `desc:<description>`, as a monitor rule's `output` does).
    pub fn output_for_selector(&self, selector: &str) -> Option<Sp<KioskOutput>> {
        self.outputs.snapshot().into_iter().find(|o| {
            let m = o.monitor();
            m.valid() && (m.matches_static_selector(selector) || o.socket_name() == selector)
        })
    }

    /// The kiosk output `client` came through.
    pub fn output_of_client(&self, client: &Client) -> Option<Sp<KioskOutput>> {
        self.outputs
            .snapshot()
            .into_iter()
            .find(|o| o.clients.any(|c| c.client == *client))
    }

    /// Notes a dialog or second window of a kiosk program.
    pub fn add_secondary(&self, window: &WindowSp) {
        self.secondary.erase_if(|w| w.expired());
        let weak = window.downgrade();
        if !self.secondary.any(|w| *w == weak) {
            self.secondary.push(weak);
        }
    }

    /// Notes the window that shows on `output`.
    pub fn set_window(&self, output: &Sp<KioskOutput>, window: &WindowSp) {
        output.window.set(window.downgrade());
    }

    /// An output became (or is) a kiosk output.
    pub fn connect(&self, monitor: &MonitorSp) {
        if !is_kiosk_output(monitor) {
            return;
        }
        if let Some(out) = self.output_for_monitor(monitor) {
            out.exec.set_command(
                &out.downgrade(),
                &monitor.active_monitor_rule.borrow().kiosk_exec,
            );
            return;
        }

        let connector = monitor.name.get();
        log!(Debug, "kiosk: output {} connects", connector);

        self.watch_lock();

        let workspace = make_workspace(monitor);
        monitor.active_workspace.set(workspace.clone());

        let out = make_shared(KioskOutput {
            connector: connector.clone(),
            monitor: Mut::new(monitor.downgrade()),
            workspace: Mut::new(workspace),
            window: Mut::new(Wp::null()),
            socket: Mut::new(None),
            clients: Mut::new(Vec::new()),
            exec: Exec::new(),
        });
        self.outputs.push(out.clone());

        self.open_socket(&out);

        // the output's place beside the desktop's
        arrange_kiosk_outputs();
        follow_desktop_power();

        out.exec.set_command(
            &out.downgrade(),
            &monitor.active_monitor_rule.borrow().kiosk_exec,
        );
    }

    /// An output stops being a kiosk output (or goes away): its program
    /// stops, its socket closes and the clients that came through it go.
    pub fn disconnect(&self, monitor: &MonitorSp) {
        let Some(out) = self.output_for_monitor(monitor) else {
            return;
        };
        log!(Debug, "kiosk: output {} disconnects", out.connector);
        self.outputs.erase_if(|o| *o == out);
        teardown_output(&out);
    }

    /// The rules were applied again: programs follow their `kiosk_exec`.
    pub fn refresh(&self) {
        for out in self.outputs.snapshot() {
            let monitor = out.monitor();
            if !monitor.valid() {
                continue;
            }
            if !is_kiosk_output(&monitor) {
                continue;
            }
            let command = monitor.active_monitor_rule.borrow().kiosk_exec.clone();
            out.exec.set_command(&out.downgrade(), &command);
        }
    }

    /// A kiosk output goes blank when the session locks and shows again when
    /// it unlocks (docs/KIOSK.md section 5): it is damaged at both.
    fn watch_lock(&self) {
        if self.lock_watched.get() {
            return;
        }
        let Some(lock) = G_SESSION_LOCK_MANAGER.try_pin() else {
            return;
        };
        self.lock_watched.set(true);
        let damage = |_: &()| {
            if let Some(renderer) = G_RENDERER.try_pin() {
                for m in kiosk_monitors() {
                    renderer.damage_monitor(&m);
                }
            }
        };
        let lock_listener = lock.events.lock.listen(damage);
        let unlock_listener = lock.events.unlock.listen(damage);
        let mut l = self.listeners.borrow_mut(); // leaf
        l.lock = lock_listener;
        l.unlock = unlock_listener;
    }

    /// Listens on the output's socket.
    fn open_socket(&self, out: &Sp<KioskOutput>) {
        let Some(compositor) = G_COMPOSITOR.try_pin() else {
            return;
        };
        let Some(dir) = self.runtime_dir() else {
            log!(
                Err,
                "kiosk: no runtime directory, {} has no socket",
                out.connector
            );
            return;
        };
        let name = socket_name(&out.connector);
        let weak = out.downgrade();
        let opened = KioskSocket::open(&compositor.event_loop(), &dir, &name, move |fd| {
            let out = weak.lock();
            if out.valid() {
                accept_client(&out, fd);
            }
        });
        match opened {
            Ok(socket) => {
                log!(
                    Debug,
                    "kiosk: {} listens on {}",
                    out.connector,
                    socket.path().display()
                );
                out.socket.set(Some(socket));
            }
            Err(e) => log!(
                Err,
                "kiosk: cannot listen on {} in {}: {}",
                name,
                dir.display(),
                e
            ),
        }
    }
}

/// A client connected to the output's socket: it is created and recorded.
fn accept_client(out: &Sp<KioskOutput>, fd: std::os::fd::OwnedFd) {
    let Some(compositor) = G_COMPOSITOR.try_pin() else {
        return;
    };
    let client = match compositor.display().create_client(fd) {
        Ok(client) => client,
        Err(e) => {
            log!(
                Err,
                "kiosk: cannot create a client on {}: {}",
                out.connector,
                e
            );
            return;
        }
    };
    let weak = out.downgrade();
    let destroy = client.events().destroy_late.listen(move |c: &Client| {
        if let Some(out) = weak.try_pin() {
            out.clients.erase_if(|k| k.client == *c);
        }
    });
    log!(Debug, "kiosk: a client connected to {}", out.connector);
    out.clients.push(KioskClient {
        client,
        _destroy: destroy,
    });
}

/// Stops what runs on an output that is gone.
fn teardown_output(out: &Sp<KioskOutput>) {
    out.exec.stop();
    // the socket closes first, so that no client connects meanwhile
    drop(out.socket.take());
    for kiosk_client in out.clients.take() {
        kiosk_client.client.destroy();
    }
    let workspace = out.workspace.get();
    if workspace.valid() {
        workspace.set_visible(false);
    }
}

/// The hidden workspace of a kiosk output: a named workspace that is not in
/// the workspace state, so that no list, protocol or dispatcher of the
/// desktop reaches it.
fn make_workspace(monitor: &MonitorSp) -> WorkspaceSp {
    let address = format!("kiosk:{}", monitor.name.get());
    let workspace = RegularWorkspace::create_named(monitor.clone(), address, String::new(), true);
    workspace.set_visible(true);
    workspace.alpha.pin().set_value_and_warp(1.0);
    workspace
}

/// Whether `dir` is usable as a kiosk socket directory.
pub fn socket_dir_usable(dir: &Path) -> bool {
    dir.is_dir()
}

global!(
    /// The kiosk outputs (created with the managers at startup).
    pub static G_KIOSK_MANAGER: KioskManager
);
