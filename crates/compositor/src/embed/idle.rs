// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.12): idle notifications and inhibitors for the embedded shell's idle
// policy. The shell's timeouts behave as the ext-idle-notify-v1
// notifications (the idle protocol: a timer per notification that input
// activity rearms, held back by inhibitors when they are obeyed, timers set
// from the `forceidle` dispatcher), reporting `Event::IdleTimeout` instead of
// `idled` and `resumed`. The inhibitors are the clients' idle inhibitors as
// the input manager decides them, the windows' idle inhibit rules and the
// shell's own.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.
//
// Activity reaches the shell's timeouts from the input events the shell is
// offered (every one of them, consumed or not, as the pointer manager's
// device listeners call the idle protocol's `on_activity` for every device event;
// pointer motions only through that protocol call, since `input.mouse.move`
// is also emitted for the compositor's simulated motions) and from
// `Host::notify_activity`; the `forceidle` dispatcher and the idle notify
// protocol call `on_activity`, `set_timers` and `recheck` too.

use std::rc::Rc;
use std::time::Duration;

use hyperwm_embed::idle::{IdleState, IdleTimeoutState, Inhibitor, InhibitorKind};
use hyperwm_embed::{Event, IdleTimeoutId, InhibitorId};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

use crate::desktop::rule::window_rule::window_rule_applicator::{
    IDLEINHIBIT_ALWAYS, IDLEINHIBIT_FOCUS, IDLEINHIBIT_FULLSCREEN, IDLEINHIBIT_NONE,
};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::wl_surface::WlSurface;
use crate::embed::events;
use crate::embed::model::window_id;
use crate::embed::registration::G_EMBED_MANAGER;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_utils::memory::dynamic_pointer_cast;

/// Marks the ids of the shell's own inhibitors (addresses never set it).
const SHELL_INHIBITOR_BIT: u64 = 1 << 63;
/// Marks the ids of window rule inhibitors (the window's address).
const RULE_INHIBITOR_BIT: u64 = 1 << 62;

/// One idle timeout of the shell.
pub struct ShellIdleTimeout {
    /// Its id.
    pub id: IdleTimeoutId,
    timeout_ms: u32,
    obey_inhibitors: bool,
    idled: Mut<bool>,
    timer: Sp<EventLoopTimer>,
}

impl Object for ShellIdleTimeout {}
hyperwm_utils::impl_castable!(ShellIdleTimeout);

impl ShellIdleTimeout {
    /// Updates.
    fn update(&self, elapsed_ms: u32, inhibited: bool) {
        // Without an event loop (the compositor is shutting down) no timer
        // can run.
        let has_loop = G_EVENT_LOOP_MANAGER.valid();
        if has_loop {
            self.timer.update_timeout(None);
        }

        if elapsed_ms == 0 && inhibited && self.obey_inhibitors {
            self.reset();
            return;
        }

        if self.timeout_ms > elapsed_ms {
            self.reset();
            if has_loop {
                self.timer
                    .update_timeout(Some(Duration::from_millis(u64::from(
                        self.timeout_ms - elapsed_ms,
                    ))));
            }
        } else {
            self.on_timer_fired();
        }
    }

    /// Handles the timer fired event.
    fn on_timer_fired(&self) {
        if self.idled.get() {
            return;
        }
        self.idled.set(true);
        events::forward(Event::IdleTimeout(IdleTimeoutState::new(self.id, true)));
    }

    /// `reset()`.
    fn reset(&self) {
        if !self.idled.get() {
            return;
        }
        self.idled.set(false);
        events::forward(Event::IdleTimeout(IdleTimeoutState::new(self.id, false)));
    }
}

/// The shell's idle state (it goes with the shell object).
#[derive(Default)]
pub struct ShellIdleState {
    /// The shell's timeouts.
    timeouts: Mut<Vec<Sp<ShellIdleTimeout>>>,
    /// The last timeout id handed out.
    last_timeout: Mut<u64>,
    /// The shell's own inhibitors and their reasons.
    inhibitors: Mut<Vec<(InhibitorId, String)>>,
    /// The last inhibitor number handed out.
    last_inhibitor: Mut<u64>,
    /// Whether the timeouts were last told the session is inhibited.
    inhibited: Mut<bool>,
    /// The idle state last reported to the shell.
    reported: Mut<Option<IdleState>>,
}

/// Registers a timeout; `None` without a shell or an event loop.
pub(crate) fn add_timeout(timeout: Duration, respect_inhibitors: bool) -> Option<IdleTimeoutId> {
    let mgr = G_EMBED_MANAGER.try_pin()?;
    let event_loop = G_EVENT_LOOP_MANAGER.try_pin()?;
    let number = mgr.idle.last_timeout.get() + 1;
    mgr.idle.last_timeout.set(number);
    let id = IdleTimeoutId(number);
    let timeout_ms = u32::try_from(timeout.as_millis()).unwrap_or(u32::MAX);
    let timer = make_shared(EventLoopTimer::new(None, Rc::new(move |_| on_timer(id))));
    let entry = make_shared(ShellIdleTimeout {
        id,
        timeout_ms,
        obey_inhibitors: respect_inhibitors,
        idled: Mut::new(false),
        timer: timer.clone(),
    });
    mgr.idle.timeouts.push(entry.clone());
    drop(mgr);
    event_loop.add_timer(timer);
    drop(event_loop);
    // As an ext-idle-notify notification starts: `update()`.
    entry.update(0, inhibited());
    Some(id)
}

/// Removes a timeout; false when there is no such timeout.
pub(crate) fn remove_timeout(id: IdleTimeoutId) -> bool {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return false;
    };
    let mut removed = Vec::new();
    mgr.idle.timeouts.with_mut(|t| {
        let (gone, kept): (Vec<_>, Vec<_>) =
            std::mem::take(t).into_iter().partition(|e| e.id == id);
        *t = kept;
        removed = gone;
    });
    drop(mgr);
    let found = !removed.is_empty();
    for entry in removed {
        remove_timer(&entry);
    }
    found
}

/// The timer leaves the event loop.
fn remove_timer(entry: &Sp<ShellIdleTimeout>) {
    entry.timer.cancel();
    if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
        event_loop.remove_timer(entry.timer.clone());
    }
}

/// A timeout's timer fired.
fn on_timer(id: IdleTimeoutId) {
    let entry = G_EMBED_MANAGER.try_pin().and_then(|mgr| {
        mgr.idle
            .timeouts
            .borrow()
            .iter()
            .find(|e| e.id == id)
            .cloned()
    });
    if let Some(entry) = entry {
        entry.on_timer_fired();
    }
}

/// The timeouts, outside the manager's borrow.
fn timeouts() -> Vec<Sp<ShellIdleTimeout>> {
    G_EMBED_MANAGER
        .try_pin()
        .map(|mgr| mgr.idle.timeouts.get())
        .unwrap_or_default()
}

/// User activity rearms every timeout.
pub fn on_activity() {
    let timeouts = timeouts();
    if timeouts.is_empty() {
        return;
    }
    let inhibited = inhibited();
    for t in timeouts {
        t.update(0, inhibited);
    }
}

/// As if `elapsed_ms` passed without activity (the
/// `forceidle` dispatcher).
pub fn set_timers(elapsed_ms: u32) {
    let inhibited = inhibited();
    for t in timeouts() {
        t.update(elapsed_ms, inhibited);
    }
}

/// The timeouts that obey inhibitors follow the inhibited state.
fn set_inhibit(inhibited: bool) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.idle.inhibited.set(inhibited);
    }
    for t in timeouts() {
        if t.obey_inhibitors {
            t.update(0, inhibited);
        }
    }
}

/// Adds an inhibitor of the shell's own.
pub(crate) fn add_inhibitor(reason: &str) -> Option<InhibitorId> {
    let mgr = G_EMBED_MANAGER.try_pin()?;
    let number = mgr.idle.last_inhibitor.get() + 1;
    mgr.idle.last_inhibitor.set(number);
    let id = InhibitorId(SHELL_INHIBITOR_BIT | number);
    mgr.idle.inhibitors.push((id, reason.to_string()));
    drop(mgr);
    inhibitors_changed();
    Some(id)
}

/// Removes an inhibitor of the shell's own; false when it has no such one.
pub(crate) fn remove_inhibitor(id: InhibitorId) -> bool {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return false;
    };
    let before = mgr.idle.inhibitors.len();
    mgr.idle.inhibitors.erase_if(|(i, _)| *i == id);
    let removed = before != mgr.idle.inhibitors.len();
    drop(mgr);
    if removed {
        inhibitors_changed();
    }
    removed
}

/// Whether the shell holds an inhibitor of its own (the input manager's
/// idle inhibitor recheck counts it for the clients' idle
/// notifications too).
pub fn shell_inhibits_idle() -> bool {
    G_EMBED_MANAGER
        .try_pin()
        .is_some_and(|mgr| !mgr.idle.inhibitors.borrow().is_empty())
}

/// The shell's inhibitors changed: the input manager rechecks the clients'
/// idle notifications, and the shell's timeouts and idle state follow.
fn inhibitors_changed() {
    if let Some(input) = G_INPUT_MANAGER.try_pin() {
        input.recheck_idle_inhibitor_status();
    }
    recheck();
}

/// Recomputes the inhibitors: the timeouts follow a change of the inhibited
/// state, and a changed state is reported (`Event::IdleChanged`).
pub fn recheck() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    drop(mgr);
    let state = idle_state();
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let was_inhibited = mgr.idle.inhibited.get();
    let changed = mgr.idle.reported.borrow().as_ref() != Some(&state);
    if changed {
        mgr.idle.reported.set(Some(state.clone()));
    }
    drop(mgr);
    if was_inhibited != state.inhibited {
        set_inhibit(state.inhibited);
    }
    if changed {
        events::forward(Event::IdleChanged(state));
    }
}

/// Whether any active inhibitor exists.
pub fn inhibited() -> bool {
    shell_inhibits_idle() || client_inhibitors().iter().any(|i| i.active)
}

/// The rule's mode as hyperctl and the window rule syntax name it.
fn rule_mode_name(mode: i32) -> &'static str {
    match mode as u8 {
        IDLEINHIBIT_ALWAYS => "always",
        IDLEINHIBIT_FULLSCREEN => "fullscreen",
        IDLEINHIBIT_FOCUS => "focus",
        _ => "none",
    }
}

/// The clients' inhibitors and the windows' idle inhibit rules, active as
/// the input manager's idle inhibitor recheck decides.
fn client_inhibitors() -> Vec<Inhibitor> {
    let mut out = Vec::new();
    if let Some(input) = G_INPUT_MANAGER.try_pin() {
        for entry in input.idle_inhibitors.borrow().iter() {
            let Some(e) = entry.try_deref() else {
                continue;
            };
            let id = InhibitorId(e.inhibitor.addr() as u64);
            let surface = e
                .inhibitor
                .try_deref()
                .map(|i| i.surface.get().lock())
                .unwrap_or_default();
            let pid = surface
                .try_deref()
                .and_then(|s| s.client())
                .map_or(0, |c| c.get_credentials().0);
            if e.non_desktop {
                // "likely meaning it's a non-desktop element. Assuming it's
                // visible."
                let mut inhibitor = Inhibitor::new(
                    id,
                    InhibitorKind::Client {
                        pid,
                        window: None,
                        visible: true,
                    },
                );
                inhibitor.active = true;
                out.push(inhibitor);
                continue;
            }
            let wl_surface = WlSurface::from_resource(surface);
            let view = wl_surface.try_deref().map(|s| s.view()).unwrap_or_default();
            let window = crate::desktop::view::window::window::Window::from_view(&view);
            let visible = view.try_deref().is_some_and(|v| {
                let alpha_nonzero = dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view)
                    .try_deref()
                    .is_none_or(|a| a.alpha_non_zero());
                v.mapped() && v.accepts_input() && alpha_nonzero
            });
            let mut inhibitor = Inhibitor::new(
                id,
                InhibitorKind::Client {
                    pid,
                    window: window.valid().then(|| window_id(&window)),
                    visible,
                },
            );
            inhibitor.active = visible;
            out.push(inhibitor);
        }
    }

    // The manual user-set inhibitors (window rules).
    for w in window_state().windows() {
        let mode = w
            .rule_applicator
            .idle_inhibit_mode()
            .borrow()
            .value_or_default();
        if mode as u8 == IDLEINHIBIT_NONE {
            continue;
        }
        let active = G_INPUT_MANAGER
            .try_pin()
            .is_some_and(|input| input.is_window_inhibiting(&w, true));
        let mut inhibitor = Inhibitor::new(
            InhibitorId(RULE_INHIBITOR_BIT | w.addr() as u64),
            InhibitorKind::Rule {
                window: window_id(&w),
                mode: rule_mode_name(mode).to_string(),
            },
        );
        inhibitor.active = active;
        out.push(inhibitor);
    }
    out
}

/// The inhibitors: the clients', the windows' rules and the shell's own.
pub fn idle_state() -> IdleState {
    let mut state = IdleState::default();
    state.inhibitors = client_inhibitors();
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        for (id, reason) in mgr.idle.inhibitors.borrow().iter() {
            state.inhibitors.push(Inhibitor::new(
                *id,
                InhibitorKind::Shell {
                    reason: reason.clone(),
                },
            ));
        }
    }
    state.inhibited = state.inhibitors.iter().any(|i| i.active);
    state
}

/// A new shell gets the idle state in its snapshot: changes from it on are
/// reported.
pub(crate) fn mark_reported() {
    let state = idle_state();
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.idle.inhibited.set(state.inhibited);
        mgr.idle.reported.set(Some(state));
    }
}

/// What goes with a shell object: its timeouts and its own inhibitors.
pub(crate) fn drop_shell_idle() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let timeouts = mgr.idle.timeouts.take();
    let had_inhibitors = !mgr.idle.inhibitors.take().is_empty();
    mgr.idle.reported.set(None);
    drop(mgr);
    for t in &timeouts {
        remove_timer(t);
    }
    drop(timeouts);
    if had_inhibitors && let Some(input) = G_INPUT_MANAGER.try_pin() {
        input.recheck_idle_inhibitor_status();
    }
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        let inhibited = client_inhibitors().iter().any(|i| i.active);
        mgr.idle.inhibited.set(inhibited);
    }
}
