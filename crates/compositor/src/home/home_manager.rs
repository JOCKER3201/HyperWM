// HyperWM: home per output (docs/HOME.md sections 2
// and 3). BSD-3-Clause, as the rest of the compositor.
//
// Owner (fleet Picture and tools): unit hidden-windows; docs/PICTURE.md
// section "Hidden windows".
//
// Going home sends the windows of an output's current workspace under the
// desktop; the desktop (the shell's Desktop layer, or the output's
// `background` and `bottom` layer surfaces) stays at the bottom. The windows
// go with the window close animation (`windowsOut`, with `fadeOut` for their
// opacity, as the close gesture sets them) and come back with the
// window open animation (`windowsIn`, with `fadeIn`), on the live windows:
// the owner's decisions (docs/HOME.md section 1).
//
// The state of an output: `HomeState::Entering` while the windows go under,
// `Entered` once they are hidden and suspended, `Leaving` while they come
// back, and no entry once they are back (`Left`). Every change is
// `Event::Home` for the embedded shell and `home>>MONITOR,STATE` on socket2
// (both dropped for an output that is gone), and `OutputInfo::home` and the
// `home` field of the `monitors` reply say whether an output is home
// (`Entering` or `Entered`).
//
// Home starts with the `home` dispatcher (`toggle`, `show`, `hide`, an
// optional output name) or the navigation's Home outcome (no shell overlay
// open on that output); an open special workspace closes first. It ends with
// the dispatcher or the Home outcome again, the activation of a window of
// that workspace when the window gets the focus, a new window on that
// workspace that takes the focus, a workspace switch on that output (at
// once), a special workspace opened there (at once), and the overview closed
// with a launch (at once). A window that maps there without taking the
// focus, or that is moved onto that workspace, is hidden at once with no
// animation. Kiosk outputs have no home; while the session is locked the
// dispatcher does nothing and home keeps its state.
//
// A later transition takes over an earlier one from where it is: leaving
// while the windows still go under animates them back from their current
// position, size and opacity, and going home while they come back animates
// them away from where they are.
//
// The navigation's hand-over (docs/HOME.md section 7): during the
// bottom-edge swipe the overview's flights carry the windows; when the swipe
// ends in Home, the overview hands over where each window is
// (`Notice::HomeFrom`, `hand_over`) and hides at once, and the close
// animation runs from there instead of the overview shrinking the running
// desk.
//
// The overview from home (docs/HOME.md section 2.4): while it is open on a
// home output, its covers show the hidden windows live (`hidden_state`'s
// `shown_by_overview`: not suspended, frame callbacks, their opacity back to
// 1 for the covers); closed without a launch it returns to home, closed with
// a launch it ends home at once.
//
// When a transition ends: every window's position, size and opacity
// animation stopped, or the transition's deadline passed (the longest of the
// animations' durations, plus a margin; spring curves have no fixed
// duration and get `SPRING_DEADLINE`). A timer on the event loop looks at
// the transitions while one runs.

use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_config::dispatchers::HomeAction;
use hyperwm_embed::Event;
use hyperwm_embed::home::HomeState;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::config::dispatchers::builtins::dispatcher_error;
use crate::config::shared::actions::config_actions::{ActionErrorCode, ActionErrorLevel};
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowSp, WindowWp, WorkspaceWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::GeometricValueType;
use crate::desktop::view::types::geometric_movable::IGeometricMovable as _;
use crate::desktop::view::window::window::{WindowAlpha, WindowState};
use crate::event::event_bus::bus;
use crate::home::hidden_state::{self, HiddenReason};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::shared_defs::DispatchResult;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The dispatcher's name.
pub const NAME: &str = "home";

/// How often a running transition is looked at.
const TICK: Duration = Duration::from_millis(16);
/// What a transition waits beyond its longest animation before it ends
/// anyway (animations that never tick, an output that draws nothing).
const DEADLINE_MARGIN: Duration = Duration::from_millis(150);
/// The deadline of a spring curve's animation, which has no fixed duration.
const SPRING_DEADLINE: Duration = Duration::from_millis(1500);

/// Where the overview's flights left an output's windows: each window's
/// address and box.
type HandOver = Vec<(String, CBox)>;

/// One window an output sent under the desktop.
#[derive(Clone, Debug, PartialEq)]
struct HomeWindow {
    window: WindowWp,
    /// Its goal box when it went under (its place in the layout).
    goal: CBox,
    /// The goal box the close animation runs to, while it runs.
    out_to: Option<CBox>,
    /// It comes back with the window open animation (a window adopted while
    /// mapping does its own).
    animate_back: bool,
}

/// One output that is home or on its way.
#[derive(Clone, Debug, PartialEq)]
struct OutputHome {
    monitor: MonitorWp,
    state: HomeState,
    /// The workspace whose windows went under.
    workspace: WorkspaceWp,
    windows: Vec<HomeWindow>,
    /// When the running transition ends at the latest.
    deadline: Option<Instant>,
}

/// The home state of every output (`G_HOME_MANAGER`).
pub struct HomeManager {
    outputs: Mut<Vec<OutputHome>>,
    /// The output whose overview is open, if it is home or was.
    overview_open_on: Mut<MonitorWp>,
    /// Where the overview's flights left the windows when a swipe went home,
    /// by output name (`Notice::HomeFrom`), until the Home outcome takes it.
    hand_over: Mut<Vec<(String, HandOver)>>,
    timer: Mut<Sp<EventLoopTimer>>,
    listeners: Mut<Vec<ListenerHandle>>,
}

impl Object for HomeManager {}
hyperwm_utils::impl_castable!(HomeManager);

global!(
    /// HyperWM's home manager.
    pub static G_HOME_MANAGER: HomeManager
);

impl HomeManager {
    /// The manager with its listeners on the event bus.
    pub fn create() -> Up<HomeManager> {
        let mgr = make_unique(HomeManager {
            outputs: Mut::new(Vec::new()),
            overview_open_on: Mut::new(MonitorWp::default()),
            hand_over: Mut::new(Vec::new()),
            timer: Mut::new(Sp::null()),
            listeners: Mut::new(Vec::new()),
        });
        let bus = bus();
        let ev = &bus.events;
        let listeners = vec![
            ev.workspace.active.listen(workspace_shown),
            ev.window.open_early.listen(window_mapping),
            ev.window.close.listen(window_unmapped),
            ev.window
                .move_to_workspace
                .listen(|(w, _ws)| window_moved(w)),
            ev.window.minimize.listen(|(w, minimized)| {
                // foreign-toplevel's `unset_minimized` activates a hidden window (docs/HOME.md section 2.3).
                if !*minimized && hidden_state::window_out_of_reach(w) {
                    bring_back(w);
                    if !hidden_state::window_out_of_reach(w) {
                        focus_state().full_window_focus(
                            w.clone(),
                            crate::desktop::state::focus_state::FOCUS_REASON_DESKTOP_STATE_CHANGE,
                            Sp::null(),
                            false,
                        );
                    }
                }
            }),
            ev.monitor.removed.listen(monitor_gone),
        ];
        drop(bus);
        mgr.listeners.set(listeners);
        mgr
    }
}

impl Drop for HomeManager {
    fn drop(&mut self) {
        let timer = self.timer.get_mut().clone();
        if timer.valid() {
            timer.cancel();
            if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
                event_loop.remove_timer(timer);
            }
        }
    }
}

// ----------------------------------------------------------------------- //
// Queries

/// The entry of `monitor`, if any.
fn entry(monitor: &MonitorSp) -> Option<OutputHome> {
    let mgr = G_HOME_MANAGER.try_pin()?;
    let weak = monitor.downgrade();
    mgr.outputs.find(|o| o.monitor == weak)
}

/// Replaces (or adds) the entry of its monitor.
fn store(home: OutputHome) {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    let old = mgr.outputs.with_mut(|outputs| {
        let old = outputs
            .iter()
            .position(|o| o.monitor == home.monitor)
            .map(|i| std::mem::replace(&mut outputs[i], home.clone()));
        if old.is_none() {
            outputs.push(home);
        }
        old
    });
    drop(old);
}

/// Drops the entry of `monitor`.
fn remove(monitor: &MonitorWp) {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    mgr.outputs
        .erase_if(|o| o.monitor == *monitor || o.monitor.expired());
}

/// Where `monitor`'s windows are on their way under the desktop and back,
/// `None` when they are in place.
pub fn home_state(monitor: &MonitorSp) -> Option<HomeState> {
    entry(monitor).map(|e| e.state)
}

/// Whether `monitor` is home: its windows go or went under the desktop
/// (`OutputInfo::home`).
pub fn is_home(monitor: &MonitorSp) -> bool {
    matches!(
        home_state(monitor),
        Some(HomeState::Entering) | Some(HomeState::Entered)
    )
}

/// Whether `window` belongs to the windows that go under the desktop when
/// `monitor` goes home: on its current workspace (also a pinned one on it).
fn belongs(window: &WindowSp, monitor: &MonitorSp, workspace: &WorkspaceWp) -> bool {
    if !window.valid() || !window.mapped() {
        return false;
    }
    if window.workspace.get().downgrade() == *workspace && workspace.valid() {
        return true;
    }
    (window.state.get() & WindowState::PINNED).any() && window.monitor.get().lock() == *monitor
}

/// Whether `window` would be under the desktop now: its workspace is the one
/// an output that is home sent under (`Entering` or `Entered`).
pub fn home_takes(window: &WindowSp) -> bool {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return false;
    };
    let outputs = mgr.outputs.snapshot();
    outputs.iter().any(|o| {
        matches!(o.state, HomeState::Entering | HomeState::Entered)
            && o.monitor.valid()
            && belongs(window, &o.monitor.lock(), &o.workspace)
    })
}

// ----------------------------------------------------------------------- //
// Events

/// The word socket2's `home` event carries for `state` (`HomeState` is
/// non-exhaustive: a state added later has no word until it gets one here).
fn state_word(state: HomeState) -> Option<&'static str> {
    match state {
        HomeState::Entering => Some("entering"),
        HomeState::Entered => Some("entered"),
        HomeState::Leaving => Some("leaving"),
        HomeState::Left => Some("left"),
        _ => None,
    }
}

/// `home>>MONITOR,STATE` on socket2 (no socket, no event: tests and early
/// startup).
fn post_home_event(monitor: &MonitorSp, state: HomeState) {
    let Some(word) = state_word(state) else {
        return;
    };
    if let Some(sock) = crate::ipc::s2::s2::sock().try_pin() {
        sock.post_event(crate::ipc::s2::s2::Event {
            event: "home".to_string(),
            data: format!("{},{word}", monitor.name.get()),
        });
    }
}

/// `Event::Home` for the embedded shell, `home>>MONITOR,STATE` on socket2,
/// and the overview's model (its `MonitorInfo::home`) and the outputs' info
/// read again.
fn announce(monitor: &MonitorSp, state: HomeState) {
    if !monitor.valid() {
        return;
    }
    log!(Debug, "home: {} {:?}", monitor.name.get(), state);
    crate::embed::events::forward(Event::Home {
        output: crate::embed::model::output_id(monitor),
        state,
    });
    post_home_event(monitor, state);
    crate::overview::manager::model_changed();
}

// ----------------------------------------------------------------------- //
// Animations

/// The animation property `name` of the user's animation configuration.
fn config(name: &str) -> Sp<hyperwm_utils::animation::animation_config::AnimationPropertyConfig> {
    animation_tree().pin().get_animation_property_config(name)
}

/// How long the longest of the animations `names` runs (0 when animations
/// are off).
fn duration_of(names: &[&str]) -> Duration {
    thread_local! {
        static PANIMENABLED: ConfigValue<i64> = ConfigValue::new("animations:enabled");
    }
    if PANIMENABLED.with(|v| v.good() && v.get() == 0) {
        return Duration::ZERO;
    }
    let mut longest = Duration::ZERO;
    for name in names {
        let config = config(name);
        if !config.valid() {
            continue;
        }
        let values = config.p_values.get();
        let Some(values) = values.try_pin() else {
            continue;
        };
        if values.internal_enabled.get() == 0 {
            continue;
        }
        let duration = if values.internal_bezier.get().starts_with("spring:") {
            SPRING_DEADLINE
        } else {
            // The speed is in tenths of a second.
            Duration::from_secs_f32((values.internal_speed.get() * 0.1).max(0.0))
        };
        longest = longest.max(duration);
    }
    longest
}

/// Sets the configurations of the window's position, size and opacity
/// animations (as the close gesture and the window mapping set them).
fn set_configs(window: &WindowSp, movement: &str, fade: &str) {
    let movement = config(movement);
    window
        .geometric
        .position_animation()
        .pin()
        .set_config(movement.clone());
    window.geometric.size_animation().pin().set_config(movement);
    window
        .presentation()
        .alpha(WindowAlpha::Fade)
        .pin()
        .set_config(config(fade));
}

/// Whether one of the window's position, size and opacity animations runs.
fn animating(window: &WindowSp) -> bool {
    window
        .geometric
        .position_animation()
        .pin()
        .is_being_animated()
        || window.geometric.size_animation().pin().is_being_animated()
        || window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .is_being_animated()
}

/// The window close animation on the live window, from where it is (or from
/// `from`, the overview's hand-over), with `windowsOut` and `fadeOut`.
/// Returns the goal box it runs to.
fn animate_out(window: &WindowSp, from: Option<CBox>) -> CBox {
    if let Some(from) = from {
        window
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(from.pos());
        window
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(from.size());
    }
    set_configs(window, "windowsOut", "fadeOut");
    let ctx = window.presentation().animate_out();
    window
        .presentation()
        .alpha(WindowAlpha::Fade)
        .pin()
        .assign(ctx.alpha.to);
    window.move_(ctx.pos.to);
    window.resize(ctx.size.to);
    damage(window);
    CBox::from_pos_size(ctx.pos.to, ctx.size.to)
}

/// The window open animation on a live window that comes back, with
/// `windowsIn` and `fadeIn`: from its current position, size and opacity
/// while it still moves (a transition taken over), else from the start of
/// the open animation (`apply_animate_in`).
pub fn animate_in(window: &WindowSp) {
    animate_in_to(window, None);
}

fn animate_in_to(window: &WindowSp, goal: Option<CBox>) {
    if !window.valid() || !window.mapped() {
        return;
    }
    let goal = goal.unwrap_or_else(|| window.geometric.geometric_box(GeometricValueType::Goal));
    set_configs(window, "windowsIn", "fadeIn");
    let alpha = window.presentation().alpha_value(WindowAlpha::Fade);
    if animating(window) || alpha > 0.0 {
        window.move_(goal.pos());
        window.resize(goal.size());
        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .assign(1.0);
    } else {
        window
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(goal.pos());
        window
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(goal.size());
        window.presentation().apply_animate_in();
    }
    damage(window);
}

/// Puts the window in place at once: its goal box and full opacity.
fn place_at_once(window: &WindowSp, goal: CBox) {
    if !window.valid() {
        return;
    }
    window
        .geometric
        .position_animation()
        .pin()
        .set_value_and_warp(goal.pos());
    window
        .geometric
        .size_animation()
        .pin()
        .set_value_and_warp(goal.size());
    window
        .presentation()
        .alpha(WindowAlpha::Fade)
        .pin()
        .set_value_and_warp(1.0);
    restore_configs(window);
    damage(window);
}

/// The configurations a mapped window has between its own animations
/// is initialized).
/// (the movement's `windowsMove` and the opacity's `fadeIn` animation configs set when the window
fn restore_configs(window: &WindowSp) {
    set_configs(window, "windowsMove", "fadeIn");
}

fn damage(window: &WindowSp) {
    if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
        renderer.damage_window(window, false);
    }
}

/// Starts the transition timer, unless it runs.
fn arm_timer() {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() else {
        return;
    };
    let timer = mgr.timer.get();
    if timer.valid() {
        timer.update_timeout(Some(TICK));
        return;
    }
    let timer = make_shared(EventLoopTimer::new(
        Some(TICK),
        Rc::new(|timer: Sp<EventLoopTimer>| {
            if tick() {
                timer.update_timeout(Some(TICK));
            }
        }),
    ));
    mgr.timer.set(timer.clone());
    drop(mgr);
    event_loop.add_timer(timer);
}

/// Looks at every running transition and ends those that are done. Returns
/// whether one still runs.
pub fn tick() -> bool {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return false;
    };
    let outputs = mgr.outputs.snapshot();
    drop(mgr);
    let now = Instant::now();
    let mut running = false;
    for home in outputs {
        if !matches!(home.state, HomeState::Entering | HomeState::Leaving) {
            continue;
        }
        let windows_done = home
            .windows
            .iter()
            .map(|w| w.window.lock())
            .all(|w| !w.valid() || !w.mapped() || !animating(&w));
        let late = home.deadline.is_none_or(|d| now >= d);
        if windows_done || late {
            let monitor = home.monitor.lock();
            match home.state {
                HomeState::Entering => finish_entering(&monitor),
                HomeState::Leaving => finish_leaving(&monitor),
                _ => {}
            }
        } else {
            running = true;
        }
    }
    running
}

// ----------------------------------------------------------------------- //
// Entering and leaving

/// Sends `monitor`'s windows under the desktop (`from`: where the overview's
/// flights left them). Returns false when the output has no home (a kiosk
/// output, no workspace) or is home already.
pub fn enter(monitor: &MonitorSp) -> bool {
    let from = take_hand_over(monitor);
    enter_from(monitor, from)
}

fn enter_from(monitor: &MonitorSp, from: Vec<(String, CBox)>) -> bool {
    if !monitor.valid() || G_HOME_MANAGER.try_pin().is_none() {
        return false;
    }
    if crate::kiosk::kiosk_manager::is_kiosk_output(monitor) {
        return false;
    }
    let previous = entry(monitor);
    if previous
        .as_ref()
        .is_some_and(|p| matches!(p.state, HomeState::Entering | HomeState::Entered))
    {
        return false;
    }

    // An open special workspace closes first and does not reopen.
    if monitor.active_special_workspace.get().valid() {
        monitor.set_special_workspace(Sp::null(), false);
    }

    let workspace = monitor.active_workspace.get();
    if !workspace.valid() {
        return false;
    }
    let workspace = workspace.downgrade();

    // The windows that go: every window of the workspace (tiled, floating, fullscreen, pinned); those already in the
    // background stay there. A window that comes back from an earlier home keeps the place it had then.
    let earlier: Vec<HomeWindow> = previous.map(|p| p.windows).unwrap_or_default();
    let shows = workspace.lock().visible();
    let animate = shows && duration_of(&["windowsOut", "fadeOut"]) > Duration::ZERO;
    let mut windows = Vec::new();
    for window in window_state().windows() {
        if !belongs(&window, monitor, &workspace) || hidden_state::window_in_background(&window) {
            continue;
        }
        let goal = earlier
            .iter()
            .find(|w| w.window == window.downgrade())
            .map(|w| w.goal)
            .unwrap_or_else(|| window.geometric.geometric_box(GeometricValueType::Goal));
        let address = format!("{:x}", window.addr());
        let start = from.iter().find(|(a, _)| *a == address).map(|(_, b)| *b);
        hidden_state::set_reason(&window, HiddenReason::Home, true, animate);
        let out_to = animate.then(|| animate_out(&window, start));
        windows.push(HomeWindow {
            window: window.downgrade(),
            goal,
            out_to,
            animate_back: true,
        });
    }

    let duration = if animate && !windows.is_empty() {
        duration_of(&["windowsOut", "fadeOut"])
    } else {
        Duration::ZERO
    };
    store(OutputHome {
        monitor: monitor.downgrade(),
        state: HomeState::Entering,
        workspace,
        windows,
        deadline: Some(Instant::now() + duration + DEADLINE_MARGIN),
    });
    announce(monitor, HomeState::Entering);

    if duration.is_zero() {
        finish_entering(monitor);
    } else {
        arm_timer();
    }
    true
}

/// The windows are under the desktop: hidden, suspended, at their places
/// again (invisibly), with no opacity.
fn finish_entering(monitor: &MonitorSp) {
    let Some(mut home) = entry(monitor) else {
        return;
    };
    if home.state != HomeState::Entering {
        return;
    }
    for record in &mut home.windows {
        let window = record.window.lock();
        if !window.valid() || !window.mapped() || !hidden_state::hidden_reasons(&window).home {
            continue;
        }
        if let Some(out_to) = record.out_to.take() {
            // Back at its place (unless the layout moved it meanwhile), with no opacity: never drawn in place.
            let now = window.geometric.geometric_box(GeometricValueType::Goal);
            let place = if now == out_to { record.goal } else { now };
            window
                .geometric
                .position_animation()
                .pin()
                .set_value_and_warp(place.pos());
            window
                .geometric
                .size_animation()
                .pin()
                .set_value_and_warp(place.size());
        }
        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(0.0);
        restore_configs(&window);
        hidden_state::set_going_under(&window, false);
    }
    home.state = HomeState::Entered;
    home.deadline = None;
    store(home);
    announce(monitor, HomeState::Entered);

    // The overview opened meanwhile shows them live.
    if overview_open_on(monitor) {
        show_in_overview(monitor, true);
    }
}

/// Brings `monitor`'s windows back: with the window open animation when
/// `animate`, else at once. Returns false when the output is not home. The
/// desktop-wide focus goes back to the window its workspace focused last.
pub fn leave(monitor: &MonitorSp, animate: bool) -> bool {
    leave_with(monitor, animate, true)
}

/// [`leave`] without the refocus (an activation focuses its own window, a
/// workspace switch and a launch focus theirs).
fn leave_quietly(monitor: &MonitorSp, animate: bool) -> bool {
    leave_with(monitor, animate, false)
}

fn leave_with(monitor: &MonitorSp, animate: bool, refocus: bool) -> bool {
    let Some(mut home) = entry(monitor) else {
        return false;
    };
    if !matches!(home.state, HomeState::Entering | HomeState::Entered) {
        return false;
    }
    let shows = home.workspace.valid() && home.workspace.lock().visible();
    let animate = animate && shows && duration_of(&["windowsIn", "fadeIn"]) > Duration::ZERO;

    home.state = HomeState::Leaving;
    let mut animated = false;
    for record in &mut home.windows {
        let window = record.window.lock();
        if !window.valid() {
            continue;
        }
        let was_under = hidden_state::hidden_reasons(&window).home;
        hidden_state::set_reason(&window, HiddenReason::Home, false, false);
        hidden_state::set_shown_by_overview(&window, false);
        if !was_under || !window.mapped() || hidden_state::window_in_background(&window) {
            record.out_to = None;
            continue;
        }
        // The goal it goes back to: its place, unless the layout moved it while it went under.
        let goal = match record.out_to.take() {
            Some(out_to) => {
                let now = window.geometric.geometric_box(GeometricValueType::Goal);
                if now == out_to { record.goal } else { now }
            }
            None => window.geometric.geometric_box(GeometricValueType::Goal),
        };
        if !record.animate_back {
            continue;
        }
        if animate {
            animate_in_to(&window, Some(goal));
            animated = true;
        } else {
            place_at_once(&window, goal);
        }
    }
    let duration = if animated {
        duration_of(&["windowsIn", "fadeIn"])
    } else {
        Duration::ZERO
    };
    home.deadline = Some(Instant::now() + duration + DEADLINE_MARGIN);
    let workspace = home.workspace.lock();
    store(home);
    announce(monitor, HomeState::Leaving);

    if duration.is_zero() {
        finish_leaving(monitor);
    } else {
        arm_timer();
    }
    if refocus {
        refocus_after_home(monitor, &workspace);
    }
    true
}

/// After home ends by the dispatcher or the Home outcome, the desktop-wide
/// focus goes back to the window the workspace focused last (docs/HOME.md
/// section 5: HyperWM gives the keyboard only to a window it would focus),
/// when no window has it and the output has the focus.
fn refocus_after_home(monitor: &MonitorSp, workspace: &crate::desktop::desktop_types::WorkspaceSp) {
    if !workspace.valid() || focus_state().window().valid() || focus_state().monitor() != *monitor {
        return;
    }
    let last = workspace.get_last_focused_window();
    if last.valid() && last.mapped() && !hidden_state::window_out_of_reach(&last) {
        focus_state().full_window_focus(
            last,
            crate::desktop::state::focus_state::FOCUS_REASON_DESKTOP_STATE_CHANGE,
            Sp::null(),
            false,
        );
    }
}

/// The windows are back in place.
fn finish_leaving(monitor: &MonitorSp) {
    let Some(home) = entry(monitor) else {
        return;
    };
    if home.state != HomeState::Leaving {
        return;
    }
    for record in &home.windows {
        let window = record.window.lock();
        if window.valid()
            && window.mapped()
            && record.animate_back
            && !hidden_state::hidden_reasons(&window).any()
        {
            restore_configs(&window);
        }
    }
    remove(&monitor.downgrade());
    announce(monitor, HomeState::Left);
}

/// Toggles home on `monitor`.
pub fn toggle(monitor: &MonitorSp) {
    if is_home(monitor) {
        leave(monitor, true);
    } else {
        enter(monitor);
    }
}

/// Puts `window` under the desktop with the other windows of a home output's
/// workspace at once, with no animation (a window moved there, or coming
/// back from the background there). It comes back with the others, with the
/// window open animation.
pub fn adopt(window: &WindowSp) {
    adopt_with(window, true);
}

fn adopt_with(window: &WindowSp, animate_back: bool) {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    let outputs = mgr.outputs.snapshot();
    drop(mgr);
    let Some(mut home) = outputs.into_iter().find(|o| {
        matches!(o.state, HomeState::Entering | HomeState::Entered)
            && o.monitor.valid()
            && belongs(window, &o.monitor.lock(), &o.workspace)
    }) else {
        return;
    };
    if !home.windows.iter().any(|w| w.window == window.downgrade()) {
        home.windows.push(HomeWindow {
            window: window.downgrade(),
            goal: window.geometric.geometric_box(GeometricValueType::Goal),
            out_to: None,
            animate_back,
        });
    }
    hidden_state::set_reason(window, HiddenReason::Home, true, false);
    if animate_back {
        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(0.0);
    }
    let monitor = home.monitor.lock();
    store(home);
    if overview_open_on(&monitor) {
        show_in_overview(&monitor, true);
    }
}

/// Brings `window` back (an activation that gives it the focus): home ends on
/// its output and it leaves the background.
pub fn bring_back(window: &WindowSp) {
    if !window.valid() {
        return;
    }
    let reasons = hidden_state::hidden_reasons(window);
    if reasons.background {
        crate::home::background::leave_background(window, true);
    }
    let monitor = home_monitor_of(window);
    if monitor.valid() {
        leave_quietly(&monitor, !overview_open_on(&monitor));
    }
}

/// The output whose home holds `window`, null when none does.
fn home_monitor_of(window: &WindowSp) -> MonitorSp {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return Sp::null();
    };
    let outputs = mgr.outputs.snapshot();
    drop(mgr);
    outputs
        .into_iter()
        .find(|o| {
            matches!(o.state, HomeState::Entering | HomeState::Entered)
                && (o.windows.iter().any(|w| w.window == window.downgrade())
                    || (o.monitor.valid() && belongs(window, &o.monitor.lock(), &o.workspace)))
        })
        .map(|o| o.monitor.lock())
        .unwrap_or_default()
}

// ----------------------------------------------------------------------- //
// The desktop model's events

/// A workspace shows: an output that is home with another workspace leaves
/// home at once (the new workspace shows as usual).
fn workspace_shown(workspace: &crate::desktop::desktop_types::WorkspaceSp) {
    if !workspace.valid() {
        return;
    }
    let monitor = workspace.monitor.get().lock();
    if !monitor.valid() {
        return;
    }
    let Some(home) = entry(&monitor) else {
        return;
    };
    if home.workspace != workspace.downgrade() {
        leave_quietly(&monitor, false);
        // A transition still bringing the windows back ends now.
        finish_leaving(&monitor);
    }
}

/// A special workspace opens on `monitor`: home ends at once there.
pub fn special_workspace_opened(monitor: &MonitorSp) {
    if is_home(monitor) {
        leave_quietly(monitor, false);
    }
}

/// A window maps: on a home output's workspace it maps already hidden, with
/// no animation; when it takes the focus, the focus brings every window back
/// (`hidden_state::focus_allowed`).
fn window_mapping(window: &WindowSp) {
    if home_takes(window) {
        adopt_with(window, false);
    }
}

/// A window unmaps: nothing of it is kept. A hidden window leaves no fading
/// copy on screen.
fn window_unmapped(window: &WindowSp) {
    let reasons = hidden_state::hidden_reasons(window);
    if reasons.any() && (hidden_state::window_hidden(window) || reasons.background) {
        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(0.0);
    }
    crate::home::background::window_unmapped(window);
    hidden_state::forget(window);
    if let Some(mgr) = G_HOME_MANAGER.try_pin() {
        let weak = window.downgrade();
        mgr.outputs.with_mut(|outputs| {
            for o in outputs.iter_mut() {
                o.windows
                    .retain(|w| w.window != weak && !w.window.expired());
            }
        });
    }
}

/// A window moved to another workspace: onto a home output's workspace it is
/// hidden at once; away from one it shows again (unless it is in the
/// background).
fn window_moved(window: &WindowSp) {
    if !window.valid() {
        return;
    }
    let takes = home_takes(window);
    let under = hidden_state::hidden_reasons(window).home;
    if takes && !under {
        adopt(window);
    } else if !takes && under {
        let goal = window.geometric.geometric_box(GeometricValueType::Goal);
        if let Some(mgr) = G_HOME_MANAGER.try_pin() {
            let weak = window.downgrade();
            mgr.outputs.with_mut(|outputs| {
                for o in outputs.iter_mut() {
                    o.windows.retain(|w| w.window != weak);
                }
            });
        }
        hidden_state::set_reason(window, HiddenReason::Home, false, false);
        hidden_state::set_shown_by_overview(window, false);
        if !hidden_state::window_in_background(window) {
            place_at_once(window, goal);
        }
    }
}

/// An output went away: its home goes with it (no events: the output is
/// gone); its windows show again where they land.
fn monitor_gone(monitor: &MonitorSp) {
    let Some(home) = entry(monitor) else {
        return;
    };
    for record in &home.windows {
        let window = record.window.lock();
        if !window.valid() {
            continue;
        }
        let under = hidden_state::hidden_reasons(&window).home;
        hidden_state::set_reason(&window, HiddenReason::Home, false, false);
        hidden_state::set_shown_by_overview(&window, false);
        if under && !hidden_state::window_in_background(&window) {
            place_at_once(
                &window,
                record.out_to.map_or(
                    window.geometric.geometric_box(GeometricValueType::Goal),
                    |_| record.goal,
                ),
            );
        }
    }
    remove(&monitor.downgrade());
    if let Some(mgr) = G_HOME_MANAGER.try_pin()
        && mgr.overview_open_on.get() == monitor.downgrade()
    {
        mgr.overview_open_on.reset();
    }
}

// ----------------------------------------------------------------------- //
// The overview

/// Whether the overview is open on `monitor`, as its notices said.
fn overview_open_on(monitor: &MonitorSp) -> bool {
    G_HOME_MANAGER
        .try_pin()
        .is_some_and(|mgr| monitor.valid() && mgr.overview_open_on.get() == monitor.downgrade())
}

/// The covers show the windows under the desktop live (`shown`), or they are
/// hidden again.
fn show_in_overview(monitor: &MonitorSp, shown: bool) {
    let Some(home) = entry(monitor) else {
        return;
    };
    if home.state != HomeState::Entered {
        return;
    }
    for record in &home.windows {
        let window = record.window.lock();
        if !window.valid() || !hidden_state::hidden_reasons(&window).home {
            continue;
        }
        // The covers draw the live window; in place it is not drawn while the overview replaces the workspace.
        window
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(if shown { 1.0 } else { 0.0 });
        hidden_state::set_shown_by_overview(&window, shown);
    }
}

/// The overview opened on `monitor` (`Notice::Opened`): from home, its covers
/// show the hidden windows live.
pub fn overview_opened(monitor: &MonitorSp) {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    mgr.overview_open_on.set(monitor.downgrade());
    drop(mgr);
    if home_state(monitor) == Some(HomeState::Entering) {
        finish_entering(monitor);
    } else {
        show_in_overview(monitor, true);
    }
}

/// The overview on `monitor` is gone (`Notice::Closed`): with a launch home
/// ends at once (the launched window gets the keyboard from the overview's
/// hand-back); without one it returns to home, the windows hidden and
/// suspended again.
pub fn overview_closed(monitor: &MonitorSp, launched: bool) {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    if mgr.overview_open_on.get() == monitor.downgrade() {
        mgr.overview_open_on.reset();
    }
    drop(mgr);
    if !is_home(monitor) {
        return;
    }
    if launched {
        // The flights carried the windows to their places: they show there at once; the hand-back focuses.
        leave_quietly(monitor, false);
    } else {
        show_in_overview(monitor, false);
    }
}

/// The overview's hand-over (`Notice::HomeFrom`): where its flights left the
/// windows of `output` (by address, output-local logical boxes) when a swipe
/// went home.
pub fn hand_over(output: &str, windows: Vec<(String, CBox)>) {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return;
    };
    mgr.hand_over.with_mut(|list| {
        list.retain(|(o, _)| o != output);
        list.push((output.to_string(), windows));
    });
}

/// Takes the hand-over of `monitor` in global coordinates.
fn take_hand_over(monitor: &MonitorSp) -> Vec<(String, CBox)> {
    let Some(mgr) = G_HOME_MANAGER.try_pin() else {
        return Vec::new();
    };
    let name = monitor.name.get();
    let origin: Vector2D = monitor.position.get();
    let taken = mgr.hand_over.with_mut(|list| {
        let i = list.iter().position(|(o, _)| *o == name)?;
        Some(list.remove(i).1)
    });
    taken
        .unwrap_or_default()
        .into_iter()
        .map(|(address, b)| (address, CBox::new(b.x + origin.x, b.y + origin.y, b.w, b.h)))
        .collect()
}

/// The navigation's Home outcome on `monitor` (`Notice::Navigation {
/// outcome: Home }`): with one of the shell's overlays open there it only
/// closes the overlay (the shell does that), else it toggles home. Nothing
/// while the session is locked.
pub fn navigation_home(monitor: &MonitorSp) {
    if crate::embed::input::session_locked() {
        let _ = take_hand_over(monitor);
        return;
    }
    if crate::embed::host::shell_overlay_open(crate::embed::model::output_id(monitor)) {
        let _ = take_hand_over(monitor);
        return;
    }
    toggle(monitor);
}

// ----------------------------------------------------------------------- //
// The dispatcher

/// `home <toggle|show|hide> [output]`.
pub fn dispatch(arg: &str) -> DispatchResult {
    match hyperwm_config::dispatchers::parse(NAME, arg) {
        Ok(hyperwm_config::dispatchers::Dispatch::Home { action, monitor }) => {
            run(action, monitor.as_deref())
        }
        Ok(other) => dispatcher_error(
            format!("{NAME}: unexpected parse {other:?}"),
            ActionErrorLevel::Error,
            ActionErrorCode::InvalidArgument,
        ),
        Err(e) => dispatcher_error(e, ActionErrorLevel::Error, ActionErrorCode::InvalidArgument),
    }
}

/// Runs a parsed `home` call: `action` on the output named `output` (`None`:
/// the focused monitor). Nothing while the session is locked; a kiosk output
/// has no home.
pub fn run(action: HomeAction, output: Option<&str>) -> DispatchResult {
    let monitor = match output {
        Some(name) => monitor_state()
            .monitors()
            .into_iter()
            .find(|m| m.valid() && m.name.get() == name)
            .unwrap_or_default(),
        None => focus_state().monitor(),
    };
    if !monitor.valid() {
        return dispatcher_error(
            format!("{NAME}: monitor not found"),
            ActionErrorLevel::Warning,
            ActionErrorCode::NotFound,
        );
    }
    if crate::embed::input::session_locked() {
        return DispatchResult::default();
    }
    match action {
        HomeAction::Toggle => toggle(&monitor),
        HomeAction::Show => {
            enter(&monitor);
        }
        HomeAction::Hide => {
            leave(&monitor, true);
        }
    }
    DispatchResult::default()
}
