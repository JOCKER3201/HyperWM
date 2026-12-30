// HyperWM (unit embed): creating and registering the
// shell, and restarting it after a panic.
//
// Contract (architect of the fleet Skeleton): the manager, its global and the
// entry points compositor-init calls; owner: embed.
//
// The shell lives in `EmbedManager::shell`; while a call into it runs, the
// box is taken out of the slot (`in_call` is set), so that host calls the
// shell makes from inside that call find the manager unborrowed. The lock
// state lives here, in the manager, not in the shell object: it survives a
// restart (docs/ARCHITECTURE.md, section 2).

use std::collections::{BTreeMap, VecDeque};
use std::rc::Rc;

use hyperwm_embed::lock::{LockOwner, LockState};
use hyperwm_embed::{
    CONTRACT_VERSION, Event, Host, Registration, RestartPolicy, Shell, ShellFactory,
};
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use crate::compositor::G_COMPOSITOR;
use crate::config::dispatchers::registry::{DispatcherOrigin, registry};
use crate::embed::gestures::TakenGesture;
use crate::embed::host::EmbedHost;
use crate::embed::idle::ShellIdleState;
use crate::embed::input::ShellInputState;
use crate::embed::scene::CommittedScene;
use crate::embed::selection::ShellSelections;
use crate::embed::text_input::ShellTextInputs;
use crate::embed::{events, idle, input, isolation, selection, snapshot, text_input};
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;

/// The embedded shell's state.
pub struct EmbedManager {
    pub(crate) factory: Mut<Option<ShellFactory>>,
    pub(crate) policy: Mut<RestartPolicy>,
    pub(crate) shell: Mut<Option<Box<dyn Shell>>>,
    pub(crate) host: Rc<EmbedHost>,
    /// When the shell panicked (for the restart policy).
    pub(crate) panics: Mut<Vec<SteadyTp>>,
    /// Restarts so far (`Snapshot::restarts`).
    pub(crate) restarts: Mut<u32>,
    /// Events raised while a shell call runs, delivered after it.
    pub(crate) queue: Mut<VecDeque<Event>>,
    /// Whether a call into the shell is running.
    pub(crate) in_call: Mut<bool>,
    /// What the registered shell said about itself.
    pub(crate) registration: Mut<Option<Registration>>,
    /// The session lock the shell holds (it outlives the shell object).
    pub(crate) lock: Mut<LockState>,
    /// Whether [`events::flush_queue`] is delivering the queue.
    pub(crate) flushing: Mut<bool>,
    /// [`stop_shell`] was called during a shell call: stop after it returns.
    pub(crate) stop_requested: Mut<bool>,
    /// Shell code panicked inside a shell call (a shell dispatcher the shell
    /// itself ran): restart after the call returns.
    pub(crate) restart_requested: Mut<bool>,
    /// [`restart_after_panic`] is running.
    pub(crate) restarting: Mut<bool>,
    /// The event bus listeners of [`events::install_event_forwarding`].
    pub(crate) listeners: Mut<Vec<ListenerHandle>>,
    /// Listeners on the bus's custom events, by event name.
    pub(crate) custom_listeners: Mut<BTreeMap<String, ListenerHandle>>,
    /// The scene the shell committed, as data for input (fleet Desktop).
    pub(crate) scene: CommittedScene,
    /// Input offered to the shell, focus targets and grabs.
    pub(crate) input: ShellInputState,
    /// The shell's idle timeouts and inhibitors.
    pub(crate) idle: ShellIdleState,
    /// The text inputs followed for the shell's keyboard.
    pub(crate) text_inputs: ShellTextInputs,
    /// The selections the shell offers.
    pub(crate) selections: ShellSelections,
    /// The gestures the shell took.
    pub(crate) gestures: Mut<Vec<TakenGesture>>,
    /// The lock state last reported to the shell (`Event::LockChanged`).
    pub(crate) reported_lock: Mut<LockState>,
    /// The tablet mode state last reported (`Event::TabletModeChanged`).
    pub(crate) reported_tablet: Mut<Option<hyperwm_embed::tablet::TabletModeState>>,
    /// Per monitor (by id): its listeners for `OutputChanged`.
    pub(crate) monitor_listeners: Mut<BTreeMap<i64, Vec<ListenerHandle>>>,
    /// Per monitor (by id): the output info last reported (the snapshot,
    /// `OutputAdded`, `OutputChanged`), so that only changes are reported.
    pub(crate) reported_outputs: Mut<BTreeMap<i64, hyperwm_embed::output::OutputInfo>>,
    /// The shell took over the lock of a session started locked
    /// (the forced lock): its unlock releases that lock too.
    pub(crate) took_forced_lock: Mut<bool>,
    /// Per monitor (by id): the style the shell gave the output for the
    /// overview (`Host::set_output_style`, contract 1.3).
    pub(crate) output_styles: Mut<BTreeMap<i64, hyperwm_embed::overview::OutputStyle>>,
    /// The monitors (by id) on which the shell shows one of its overlays
    /// (`Host::set_shell_overlay`, contract 1.3).
    pub(crate) shell_overlays: Mut<std::collections::BTreeSet<i64>>,
    /// The theme the shell handed over for the overview (`Host::set_shell_theme`, contract 1.10).
    pub(crate) shell_theme: Mut<Option<hyperwm_embed::overview::ShellTheme>>,
}

impl Object for EmbedManager {}

impl EmbedManager {
    /// A manager for `factory` with `policy`, no shell created yet.
    pub fn new(factory: ShellFactory, policy: RestartPolicy) -> EmbedManager {
        EmbedManager {
            factory: Mut::new(Some(factory)),
            policy: Mut::new(policy),
            shell: Mut::new(None),
            host: Rc::new(EmbedHost::default()),
            panics: Mut::new(Vec::new()),
            restarts: Mut::new(0),
            queue: Mut::new(VecDeque::new()),
            in_call: Mut::new(false),
            registration: Mut::new(None),
            lock: Mut::new(LockState::Unlocked),
            flushing: Mut::new(false),
            stop_requested: Mut::new(false),
            restart_requested: Mut::new(false),
            restarting: Mut::new(false),
            listeners: Mut::new(Vec::new()),
            custom_listeners: Mut::new(BTreeMap::new()),
            scene: CommittedScene::default(),
            input: ShellInputState::default(),
            idle: ShellIdleState::default(),
            text_inputs: ShellTextInputs::default(),
            selections: ShellSelections::default(),
            gestures: Mut::new(Vec::new()),
            reported_lock: Mut::new(LockState::Unlocked),
            reported_tablet: Mut::new(None),
            monitor_listeners: Mut::new(BTreeMap::new()),
            reported_outputs: Mut::new(BTreeMap::new()),
            took_forced_lock: Mut::new(false),
            output_styles: Mut::new(BTreeMap::new()),
            shell_overlays: Mut::new(std::collections::BTreeSet::new()),
            shell_theme: Mut::new(None),
        }
    }

    /// Whether a shell is registered (also while a call into it runs).
    pub fn active(&self) -> bool {
        self.shell.is_some() || self.in_call.get()
    }

    /// Restarts so far.
    pub fn restarts(&self) -> u32 {
        self.restarts.get()
    }

    /// The registered shell's registration, if a shell is registered.
    pub fn registration(&self) -> Option<Registration> {
        self.registration.get()
    }
}

global!(
    /// The embedded shell (unset for the standalone `hyperwm`).
    pub static G_EMBED_MANAGER: EmbedManager
);

/// Creates the shell with the factory and registers it with the current
/// snapshot (compositor-init calls it once the compositor runs).
pub fn start_shell(factory: ShellFactory, policy: RestartPolicy) {
    if G_EMBED_MANAGER.valid() {
        // A second shell would replace the first one's manager under its
        // running calls; the embedding binary passes one factory.
        crate::log!(
            Err,
            "embed: a shell is already embedded, ignoring the second one"
        );
        return;
    }

    G_EMBED_MANAGER.set(make_unique(EmbedManager::new(factory, policy)));
    events::install_event_forwarding();
    input::install_input_offering();
    text_input::install();
    // Window effects are offered to the shell (fleet Picture and tools).
    crate::embed::transforms::install_effect_offering();
    create_and_register();
}

/// Unregisters the shell (`Shell::unregistering`) and drops it (shutdown).
pub fn stop_shell() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };

    if mgr.in_call.get() {
        // The shell asked for the shutdown from inside a call (the `exit`
        // dispatcher): it cannot be called again before that call returns.
        mgr.stop_requested.set(true);
        return;
    }
    let mut shell = mgr.shell.take();
    drop(mgr);

    // Not through `call_shell`: events raised while the shell unregisters
    // are not delivered to it any more.
    if let Some(shell) = shell.as_mut() {
        isolation::run_isolated(|| shell.unregistering());
    }

    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        isolation::drop_shell(shell);
        return;
    };
    mgr.registration.set(None);
    mgr.queue.borrow_mut().clear();
    drop(mgr);

    // The shell's exit function (`unregistering`) runs first, then what it
    // registered, then its code (the shell object).
    drop_shell_parts();
    isolation::drop_shell(shell);
    input::remove_input_offering();
    text_input::remove();
    crate::embed::transforms::remove_effect_offering();
    events::remove_event_forwarding();
    // The factory came from the embedding binary: what it captured drops as
    // shell code.
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        let factory = mgr.factory.take();
        drop(mgr);
        if isolation::run_isolated(move || drop(factory)).is_none() {
            crate::log!(Err, "embed: dropping the shell factory panicked");
        }
    }
    G_EMBED_MANAGER.reset();
}

/// Whether a shell is registered.
pub fn shell_active() -> bool {
    G_EMBED_MANAGER.try_pin().is_some_and(|mgr| mgr.active())
}

/// Drops the shell after a panic and, unless the restart policy is
/// exhausted, creates and registers a new one.
///
/// Called right after the panicked call unwound (by
/// [`isolation::call_shell`]); called while a shell call runs, it restarts
/// once that call returns. A new shell that panics while it registers is
/// restarted by the same loop, not by recursion.
pub fn restart_after_panic() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };

    if mgr.in_call.get() || mgr.restarting.get() {
        mgr.restart_requested.set(true);
        return;
    }
    mgr.restarting.set(true);
    drop(mgr);

    loop {
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return;
        };
        mgr.restart_requested.set(false);
        drop(mgr);

        restart_once();

        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return;
        };
        if !mgr.restart_requested.get() {
            mgr.restarting.set(false);
            return;
        }
    }
}

/// One step of [`restart_after_panic`]: drops the shell, applies the restart
/// policy and registers a new shell.
fn restart_once() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };

    let name = mgr
        .registration
        .borrow()
        .as_ref()
        .map(|r| r.name.clone())
        .unwrap_or_default();
    // The panicked shell object: `call_shell` and `call_shell_dispatcher`
    // leave it in its slot, so that its parts go first.
    let shell = mgr.shell.take();
    mgr.registration.set(None);
    // Events raised before the restart are stale: the new shell gets a
    // snapshot instead.
    mgr.queue.borrow_mut().clear();
    drop(mgr);

    drop_shell_parts();
    isolation::drop_shell(shell);

    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let policy = mgr.policy.get();
    let now = steady_now();
    mgr.panics
        .erase_if(|t| now.saturating_sub(*t) > policy.window);
    mgr.panics.push(now);

    if mgr.panics.len() > policy.max_restarts as usize {
        crate::log!(
            Crit,
            "embed: shell {} panicked {} times within {:?}, it stays down",
            name,
            mgr.panics.len(),
            policy.window
        );
        return;
    }

    mgr.restarts.set(mgr.restarts.get() + 1);
    crate::log!(
        Err,
        "embed: shell {} panicked, restarting it (restart {})",
        name,
        mgr.restarts.get()
    );
    drop(mgr);

    create_and_register();
}

/// Whether the shell's lock has lost its owner: the shell is gone (or not yet registered after a start that was
/// locked) and holds no lock screen, so the compositor draws its own locked screen
/// (`Renderer::lock_missing_elements`).
pub fn shell_lock_owner_gone() -> bool {
    G_EMBED_MANAGER.try_pin().is_some_and(|mgr| {
        matches!(
            mgr.lock.get(),
            LockState::Locked {
                owner: LockOwner::Shell,
                owner_gone: true
            }
        )
    })
}

/// The session lock as the embedding interface reports it: the shell's
/// lock (which outlives the shell object), else a client's lock through
/// ext-session-lock-v1 (the session lock manager's locked state), whose
/// lock screen counts as gone once the lock manager considers it missing
/// (the lock-dead screen's condition).
pub fn lock_state() -> LockState {
    let own = G_EMBED_MANAGER
        .try_pin()
        .map(|mgr| mgr.lock.get())
        .unwrap_or_default();
    if own.is_locked() {
        return own;
    }
    if let Some(slm) = G_SESSION_LOCK_MANAGER.try_pin()
        && slm.is_session_locked()
        && !slm.is_shell_locked()
    {
        // The lock manager does not name the locking client; its pid
        // stays unknown (0), as the contract allows.
        return LockState::Locked {
            owner: LockOwner::Client { pid: 0 },
            owner_gone: slm.shall_consider_lock_missing(),
        };
    }
    LockState::Unlocked
}

/// Tells the shell a changed lock state (`Event::LockChanged`), once per
/// change: the shell's own lock and the lock manager's `lock` and `unlock`
/// events come here.
pub(crate) fn report_lock() {
    let state = lock_state();
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if mgr.reported_lock.replace(state) == state {
        return;
    }
    drop(mgr);
    input::lock_changed();
    events::forward(Event::LockChanged(state));
}

/// What goes away with a shell object (hyperwm-embed, "Isolation"), before
/// the object itself is dropped; a lock it holds stays, with the
/// compositor's own locked screen until the new shell draws its lock screen.
fn drop_shell_parts() {
    // The registry drops the shell's dispatcher closures: their `Drop` is
    // shell code.
    if isolation::run_isolated(|| registry().unregister_origin(DispatcherOrigin::Shell)).is_none() {
        crate::log!(Err, "embed: dropping the shell's dispatchers panicked");
    }
    // The scene's data: no element takes input or focus any more.
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.scene.clear();
        mgr.gestures.borrow_mut().clear();
        mgr.reported_tablet.set(None);
        mgr.reported_outputs.borrow_mut().clear();
        // The overview's style, the overlay flags and the theme were the shell's.
        mgr.output_styles.borrow_mut().clear();
        mgr.shell_overlays.borrow_mut().clear();
        mgr.shell_theme.set(None);
    }
    // The overview reads HyperWM's own style and no overlay with its next model (overview-glue), and the shell's
    // files for its theme unless a shell registered again hands its theme over first (contract 1.10).
    crate::overview::manager::model_changed();
    crate::overview::manager::shell_theme_gone();
    // The shell's window transforms go (the window effects it took finish),
    // its watched window textures stop, its descriptor watches and timers
    // leave the event loop; then the compositor stops drawing its elements
    // and using its images, and waits until the GPU has finished every
    // submission on the shared queue, so that the shell object's Drop may
    // destroy its Vulkan objects (fleet Picture and tools, unit
    // embed-render).
    crate::embed::transforms::drop_shell_transforms();
    crate::embed::textures::drop_shell_textures();
    crate::embed::event_loop::drop_shell_event_sources();
    crate::embed::render::drop_shell_render();
    // The gamma ramps and CTMs the shell set are restored, as GammaControl
    // and CTMControl do when their client goes away.
    if let Some(gamma) = crate::protocols::gamma_control::PROTO_GAMMA.try_pin() {
        gamma.clear_shell_gamma();
    }
    if let Some(ctm) = crate::protocols::ctm_control::PROTO_CTM.try_pin() {
        ctm.clear_shell_ctm();
    }
    // Its idle timeouts and own inhibitors, its grabs, the keyboard focus of
    // its elements (back to the window that had it), its cursor shape, the
    // selections it owns (cancelled) and its reserved areas.
    idle::drop_shell_idle();
    input::drop_shell_input();
    selection::drop_shell_selections();
    crate::embed::host::drop_shell_reserved_areas();
    // Its output overrides (contract 1.6): the workspaces take the rules' and
    // options' layout and gaps again.
    crate::embed::settings::drop_shell_overrides();
    text_input::reset_reported();

    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if let LockState::Locked {
        owner: LockOwner::Shell,
        ..
    } = mgr.lock.get()
    {
        mgr.lock.set(LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true,
        });
        // The compositor's own locked screen (the lock-dead screen, `Renderer::render_lockscreen`) is drawn while `owner_gone` is set: every output is drawn anew.
        if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
            use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
            for monitor in crate::state::monitor_state::monitor_state().monitors() {
                renderer.damage_monitor(&monitor);
            }
        }
    }
}

/// Creates a shell object with the factory and registers it.
fn create_and_register() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let Some(factory) = mgr.factory.get() else {
        return;
    };
    drop(mgr);

    let created = isolation::run_isolated(move || {
        let shell = factory();
        let registration = shell.registration();
        (shell, registration)
    });

    let (shell, registration) = match created {
        Some(created) => created,
        None => {
            // The factory or `registration` panicked: counts as a panic of
            // the shell.
            restart_after_panic();
            return;
        }
    };

    if !CONTRACT_VERSION.serves(registration.contract) {
        crate::log!(
            Crit,
            "embed: shell {} was built against contract {}.{}, the compositor implements {}.{}; not registering it",
            registration.name,
            registration.contract.major,
            registration.contract.minor,
            CONTRACT_VERSION.major,
            CONTRACT_VERSION.minor
        );
        isolation::drop_shell(Some(shell));
        return;
    }

    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        isolation::drop_shell(Some(shell));
        return;
    };
    crate::log!(
        Info,
        "embed: registering shell {} (contract {}.{}, restarts {})",
        registration.name,
        registration.contract.major,
        registration.contract.minor,
        mgr.restarts.get()
    );
    // Events the factory raised are older than the snapshot.
    mgr.queue.borrow_mut().clear();
    if let Some(policy) = registration.restart_policy {
        mgr.policy.set(policy);
    }
    // A session started locked (`--locked`): the compositor's own locked
    // screen stands in for the shell's lock screen until the shell takes the
    // lock (hyperwm-embed, `lock`); otherwise it stands in for a locker
    // client.
    let start_locked = G_COMPOSITOR.try_pin().is_some_and(|c| c.start_locked.get());
    if start_locked && registration.features.lock_screen && !mgr.lock.get().is_locked() {
        mgr.lock.set(LockState::Locked {
            owner: LockOwner::Shell,
            owner_gone: true,
        });
        // The forced lock of `init_server` is the lock this stands for: it
        // stays the lock manager's until the shell takes it over with
        // `Host::lock` (`shell_lock`), whose unlock releases it too.
        mgr.took_forced_lock.set(true);
    }
    mgr.registration.set(Some(registration));
    mgr.shell.set(Some(shell));
    let host: Rc<dyn Host> = mgr.host.clone();
    drop(mgr);
    // The snapshot carries the state; changes from here on are reported.
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.reported_lock.set(lock_state());
        mgr.reported_tablet.set(Some(snapshot::tablet_mode_state()));
    }
    idle::mark_reported();
    text_input::mark_reported();
    // The shell's virtual keyboard exists from the start (contract 1.9): clients see a keyboard on the seat before
    // its first key, also on a machine without a physical one.
    super::virtual_keyboard::ensure_device();

    let snapshot = snapshot::snapshot();
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        let outputs = snapshot
            .outputs
            .iter()
            .map(|o| (o.id.0, o.clone()))
            .collect();
        let old = mgr.reported_outputs.replace(outputs);
        drop(mgr);
        drop(old);
    }
    // A shell built before contract 1.10 never hands its theme over: the overview reads the shell's files itself.
    let hands_theme_over = G_EMBED_MANAGER
        .try_pin()
        .and_then(|mgr| mgr.registration.get())
        .is_some_and(|registration| {
            registration
                .contract
                .serves(hyperwm_embed::ContractVersion {
                    major: 1,
                    minor: 10,
                })
        });
    if !hands_theme_over {
        crate::overview::manager::shell_theme_gone();
    }
    isolation::call_shell(move |shell| shell.registered(host, snapshot));
}
