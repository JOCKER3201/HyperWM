// HyperWM: the overview's manager in the compositor (docs/OVERVIEW.md sections 3 and 12). It
// owns hyperwm-overview's `Overviews`, refreshes its model from the desktop model, drives its clock on the event loop
// (a timer at `Overviews::next_deadline` and the output frames while it animates), damages the work areas it draws in,
// and applies its effects. BSD-3-Clause, as the rest of the compositor.
//
// How it runs: every entry point (input, the dispatcher, the navigation gesture, the clock) brings the model up to
// date first (`refresh_model`: nothing is rebuilt while the desktop model did not change), calls into `Overviews`
// without holding anything the desktop model reaches, and then `flush`es: the queued effects run as direct calls on
// the desktop model and events for the shell, the model is read again after them (the calls change it), the keyboard
// focus target follows the overview, the work areas it draws in are damaged, and the timer is armed for the next
// frame while something animates, else for the next deadline. Events of the desktop model only mark the model stale
// and schedule one refresh on the event loop (several events of one change refresh once).
//
// The theme (overview-scene's `ThemeSource`) has its own clock: the shell's `regenerate` timer is a deadline the
// manager's timer includes, and the worker that decodes a wallpaper wakes the event loop through an eventfd when its
// colours are ready. Its values come from the shell's push while a shell is registered (`push_shell_theme`, from
// `Host::set_shell_theme`); otherwise from the shell's files (`hyper-shell.lua` and the state file, read leniently),
// which a hypertk-luaconf watcher of the manager's own follows (its fd and debounce timer on the compositor's event
// loop) for as long as no push lasts. With an embedded shell the files are not read at the start: the overview keeps
// the defaults until the push, and reads the files only when the shell goes without one (`shell_theme_gone`). The
// icon theme of the app identities follows the theme's `icon_theme`.
//
// The timer steps an output that animates at its refresh rate and the damage of its work area schedules the
// output's frame, as the animation manager ticks on its own timer at the refresh rate and damages what moves;
// the renderer's frames do not drive the animation (the pass element draws the state of the last tick).
//
// Owner (fleet Overview): unit overview-glue; docs/OVERVIEW.md section 12.

//! The overview's manager.

use std::cell::Cell;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hypertk_luaconf::watch::{Debounce, Watcher};
use hyperwm_embed::overview::ShellTheme;

use hyperwm_overview::model::Model;
use hyperwm_overview::overview::KeyboardMode;
use hyperwm_overview::overviews::Overviews;
use hyperwm_overview::time::Time;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{EventSource, FdMask};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::event::event_bus::bus;
use crate::helpers::time::time::steady_now;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::overview::apps::AppIdentities;
use crate::overview::text::FontMeasurer;
use crate::overview::theme::ThemeSource;
use crate::render::renderer::G_RENDERER;

/// The frame interval while an output animates and its refresh rate is unknown.
const DEFAULT_FRAME: Duration = Duration::from_micros(16_667);

/// How many rounds of effects one flush runs at most (an effect changes the desktop model, the new model may queue
/// more effects); more would be a loop between the overview and the desktop model.
const MAX_FLUSH_ROUNDS: usize = 8;

/// The overview's manager (`G_OVERVIEW_MANAGER`).
pub struct OverviewManager {
    /// Every output's overview.
    pub overviews: Mut<Overviews>,
    /// The theme and the shell's `draw_wallpaper` (overview-scene's).
    pub theme: Mut<crate::overview::theme::ThemeSource>,
    /// The text measurer (overview-scene's).
    pub text: crate::overview::text::FontMeasurer,
    /// The app identities (overview-scene's).
    pub apps: Mut<crate::overview::apps::AppIdentities>,
    /// The manager itself, for the deferred refresh and the timer.
    this: Mut<Wp<OverviewManager>>,
    /// The clock's timer on the event loop.
    timer: Mut<Sp<EventLoopTimer>>,
    /// The listeners on the event bus and the session lock manager.
    listeners: Mut<Vec<ListenerHandle>>,
    /// The model the overviews have.
    model: Mut<Option<Model>>,
    /// The desktop model changed since the last refresh.
    dirty: Cell<bool>,
    /// A refresh waits for the event loop.
    refresh_scheduled: Cell<bool>,
    /// A window was mapped since the last refresh (`Overviews::window_opened` follows the refresh).
    window_opened: Cell<bool>,
    /// The session lock as the overviews know it.
    locked: Cell<bool>,
    /// A flush runs.
    flushing: Cell<bool>,
    /// The outputs whose work area showed the overview at the last damage.
    shown: Mut<Vec<String>>,
    /// The output that showed the navigation card at the last damage (added by unit overview-render: the card is drawn
    /// anywhere on its output, also while the overview does not show).
    card_shown: Mut<Option<String>>,
    /// The overview holds the keyboard (the last state the focus target followed).
    holds_keyboard: Cell<bool>,
    /// The client surface that had the keyboard when the overview took it; returned to when the overview lets go
    /// without handing the keyboard to a window itself.
    focus_return: Mut<Option<Wp<crate::protocols::core::compositor::WlSurfaceResource>>>,
    /// The watcher of the shell's files while the theme reads them (`watch_shell_files`).
    watcher: Mut<Option<Watcher>>,
    /// The watcher's debounce timer and fd on the event loop (in that order).
    watch_sources: Mut<Vec<EventSource>>,
    /// The manager's other sources on the event loop (the theme worker's eventfd).
    sources: Mut<Vec<EventSource>>,
}

impl Object for OverviewManager {
    fn destructor(&self) {
        let timer = self.timer.take();
        if timer.valid() {
            timer.cancel();
            if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
                event_loop.remove_timer(timer);
            }
        }
        for source in self
            .sources
            .take()
            .into_iter()
            .chain(self.watch_sources.take())
        {
            source.remove();
        }
        crate::overview::input::reset_route();
        // A swipe under way was this manager's: the next manager's bottom swipes start afresh.
        crate::overview::navigation::reset();
        // The pass element's textures (text, symbols, icons) go with the overview, before the renderer in the
        // compositor's teardown (added by unit overview-render).
        crate::render::pass::overview_pass_element::forget_all();
    }
}
hyperwm_utils::impl_castable!(OverviewManager);

impl OverviewManager {
    /// The manager: its overviews, theme, measurer and app identities, its timer on the event loop and its listeners
    /// (configuration reloads, monitors, windows, workspaces, the session lock, the shell's styles).
    pub fn create() -> Up<OverviewManager> {
        // With an embedded shell the theme waits for the shell's push (no second evaluator of the shell's files).
        let embedded = crate::embed::registration::G_EMBED_MANAGER.valid()
            || G_COMPOSITOR
                .try_pin()
                .is_some_and(|c| c.embedded_shell.with(|s| s.is_some()));
        let mut theme = if embedded {
            ThemeSource::for_shell()
        } else {
            ThemeSource::new()
        };
        if let Some(pushed) = crate::embed::host::pushed_shell_theme() {
            theme.set_pushed(pushed, OverviewManager::now());
        }
        let apps = AppIdentities::with_icon_theme(&theme.settings().icon_theme);
        let mgr = OverviewManager::create_with(theme, FontMeasurer::new(), apps);
        mgr.watch_shell_files();
        mgr.wake_on_theme();
        mgr
    }

    /// [`OverviewManager::create`] with a given theme source, measurer and app identities (tests: fixture fonts and
    /// entries).
    pub fn create_with(
        theme: ThemeSource,
        text: FontMeasurer,
        apps: AppIdentities,
    ) -> Up<OverviewManager> {
        crate::overview::input::reset_route();
        let mgr = make_unique_cyclic(|this: &Wp<OverviewManager>| OverviewManager {
            // HyperWM: the compositor sends the windows under the desktop when a swipe goes home (docs/HOME.md section 7).
            overviews: Mut::new({
                let mut overviews = Overviews::new();
                overviews.shared.home_hand_over = true;
                overviews
            }),
            theme: Mut::new(theme),
            text,
            apps: Mut::new(apps),
            this: Mut::new(this.clone()),
            timer: Mut::new(Sp::null()),
            listeners: Mut::new(Vec::new()),
            model: Mut::new(None),
            dirty: Cell::new(true),
            refresh_scheduled: Cell::new(false),
            window_opened: Cell::new(false),
            locked: Cell::new(false),
            flushing: Cell::new(false),
            shown: Mut::new(Vec::new()),
            card_shown: Mut::new(None),
            holds_keyboard: Cell::new(false),
            focus_return: Mut::new(None),
            watcher: Mut::new(None),
            watch_sources: Mut::new(Vec::new()),
            sources: Mut::new(Vec::new()),
        });

        // The clock.
        let weak = mgr.downgrade();
        let timer = make_shared(EventLoopTimer::new(
            None,
            Rc::new(move |_| {
                if let Some(this) = weak.try_pin() {
                    this.tick();
                }
            }),
        ));
        if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
            event_loop.add_timer(timer.clone());
        }
        mgr.timer.set(timer);

        // The input route first: it is installed before the shell's input offering, so the overview is offered input
        // before the shell's elements (docs/OVERVIEW.md section 4).
        let mut listeners = crate::overview::input::install_listeners();
        listeners.extend(model_listeners());
        if let Some(slm) = G_SESSION_LOCK_MANAGER.try_pin() {
            listeners.push(slm.events.lock.listen(|_| lock_changed()));
            listeners.push(slm.events.unlock.listen(|_| lock_changed()));
        }
        mgr.listeners.set(listeners);

        mgr.refresh_model();
        mgr.flush();
        mgr
    }

    /// Whether the overview is enabled (`desktop:overview`).
    pub fn enabled() -> bool {
        thread_local! {
            // Read as an integer, which takes the bool storage too.
            static POVERVIEW: ConfigValue<i64> = ConfigValue::new("desktop:overview");
        }
        POVERVIEW.with(|v| !v.good() || v.get() != 0)
    }

    /// The monotonic time now (the compositor's clock).
    pub fn now() -> Time {
        steady_now()
    }

    /// Refreshes the overviews' model from the desktop model (`crate::overview::model::snapshot`).
    pub fn refresh_model(&self) {
        let model = crate::overview::model::snapshot();
        let locked = crate::embed::input::session_locked();
        let now = OverviewManager::now();
        let changed = self.dirty.replace(false) || self.model.borrow().as_ref() != Some(&model);
        let opened = self.window_opened.replace(false);
        let mut overviews = self.overviews.borrow_mut();
        if changed {
            overviews.update_model(&model, &self.text, now);
            self.model.set(Some(model));
        }
        if self.locked.get() != locked {
            self.locked.set(locked);
            if locked && overviews.navigation.active() {
                // A swipe under way ends cancelled before the lock refuses its events: its windows fly back to
                // their places on the desk and its card leaves (the shell's stale timer, which would have ended it, is not ported).
                overviews.navigation_cancel(now);
            }
            overviews.set_locked(locked, now);
        }
        if opened {
            overviews.window_opened(now);
        }
        // `desktop:overview` turned off while it is open: it closes, and nothing opens it until it is on again.
        if overviews.shared.recents_screen.is_some() && !OverviewManager::enabled() {
            overviews.close(now);
        }
    }

    /// Advances the overviews to now, applies their effects, schedules the next frame or deadline and damages the work
    /// areas that change.
    pub fn tick(&self) {
        self.refresh_model();
        let now = OverviewManager::now();
        self.overviews.borrow_mut().advance(now);
        if self.theme.borrow_mut().advance(now) {
            self.redraw();
        }
        self.flush();
    }

    /// Applies the effects queued in the overviews (`crate::overview::actions::apply`), then lets the keyboard focus
    /// target follow, damages the work areas and arms the clock.
    pub fn flush(&self) {
        if self.flushing.replace(true) {
            // A flush that runs already takes the new effects in its next round.
            return;
        }
        for _ in 0..MAX_FLUSH_ROUNDS {
            // The keyboard target first: a launch hands the keyboard back before its calls focus a window.
            self.follow_keyboard();
            let effects = self.overviews.borrow_mut().take_effects();
            if effects.is_empty() {
                break;
            }
            crate::overview::actions::apply(effects);
            // The calls changed the desktop model: the overviews read it before anything else happens.
            self.refresh_model();
        }
        self.flushing.set(false);
        self.follow_keyboard();
        self.damage();
        self.schedule();
    }

    /// Runs `f` on the overviews with the time now, after bringing the model up to date, then flushes: the entry
    /// point for input, the dispatcher and the navigation gesture.
    pub fn run<R>(&self, f: impl FnOnce(&mut Overviews, Time) -> R) -> R {
        self.refresh_model();
        let now = OverviewManager::now();
        let result = f(&mut self.overviews.borrow_mut(), now);
        self.flush();
        result
    }

    /// The desktop model changed: one refresh (and flush) runs on the event loop.
    pub fn schedule_refresh(&self) {
        self.dirty.set(true);
        self.schedule_model_read();
    }

    /// One refresh (and flush) runs on the event loop; it gives the overviews a new model only when it differs from
    /// theirs (or a change was marked meanwhile).
    pub fn schedule_model_read(&self) {
        if self.refresh_scheduled.get() {
            return;
        }
        let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() else {
            return;
        };
        self.refresh_scheduled.set(true);
        let this = self.this.get();
        event_loop.do_later(move || {
            if let Some(this) = this.try_pin() {
                this.refresh_scheduled.set(false);
                this.refresh_model();
                this.flush();
            }
        });
    }

    /// Whether the overview on `output` shows now.
    pub fn shows(&self, output: &str) -> bool {
        self.overviews.borrow().shows(output)
    }

    /// [`Self::shows`] for callers that may run inside [`Self::run`] (the shell's calls): false while the overviews
    /// are borrowed, instead of a panic.
    pub fn shows_unless_busy(&self, output: &str) -> bool {
        self.overviews
            .try_borrow()
            .is_ok_and(|overviews| overviews.shows(output))
    }

    /// Whether the overview holds the keyboard (as the focus target last followed it).
    pub fn holds_keyboard(&self) -> bool {
        self.holds_keyboard.get()
    }

    /// The surface a shell element returns the keyboard to while the overview holds it: the overview returns it when
    /// it lets go, unless it took the keyboard from a surface itself (`crate::overview::input::keep_keyboard_return`).
    pub(crate) fn keep_focus_return(
        &self,
        surface: Wp<crate::protocols::core::compositor::WlSurfaceResource>,
    ) {
        let own = self
            .focus_return
            .borrow()
            .as_ref()
            .is_some_and(|own| own.valid());
        if !own {
            self.focus_return.set(Some(surface));
        }
    }

    /// The keyboard target follows the overview (docs/OVERVIEW.md section 1 item 3): while it holds the keyboard no
    /// client has it; when it lets go without handing it to a window (no hand-back pending), the surface that had it
    /// gets it back, unless the compositor gave it to a client meanwhile. A hand-back is pending while an overview
    /// that hands the keyboard back on demand still shows or its 120 ms timer runs (its `OnDemand` mode itself stays
    /// until it opens again); the return waits for queued effects, whose calls may focus a window first.
    fn follow_keyboard(&self) {
        let (holds, hand_back, queued) = {
            let overviews = self.overviews.borrow();
            let holds = overviews.keyboard_target().is_some();
            let hand_back = overviews.outputs.values().any(|overview| {
                overview.keyboard() == KeyboardMode::OnDemand
                    && (overview.shown() || overview.timers.focus.running())
            });
            (holds, hand_back, !overviews.effects.is_empty())
        };
        let held = self.holds_keyboard.replace(holds);
        if holds && !held {
            let current = crate::overview::input::client_keyboard_focus();
            self.focus_return.set(Some(current));
            crate::overview::input::clear_client_keyboard_focus();
        } else if !holds && !hand_back && !queued {
            if let Some(surface) = self.focus_return.take() {
                crate::overview::input::return_keyboard_focus(surface);
            }
        }
    }

    /// Damages the work area of every output that shows the overview or showed it at the last damage, and the whole
    /// output that shows the navigation card or showed it at the last damage.
    fn damage(&self) {
        let shown: Vec<String> = {
            let overviews = self.overviews.borrow();
            overviews
                .outputs
                .keys()
                .filter(|output| overviews.shows(output))
                .cloned()
                .collect()
        };
        let card = {
            let overviews = self.overviews.borrow();
            let card = &overviews.navigation.card;
            card.shown.then(|| card.output.clone())
        };
        let previous_card = self.card_shown.replace(card.clone());
        let previous = self.shown.replace(shown.clone());
        if previous != shown {
            // The pointer's focus follows the overview coming or going (as the focus is refreshed when a layer surface
            // maps or unmaps): the overview takes the hover, or the client under the cursor gets it back.
            if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
                event_loop.do_later(|| {
                    if let Some(im) = G_INPUT_MANAGER.try_pin() {
                        im.simulate_mouse_movement();
                    }
                });
            }
        }
        let Some(renderer) = G_RENDERER.try_pin() else {
            // No renderer (the glue's tests): nothing to damage.
            return;
        };
        for output in shown.iter().chain(previous.iter()) {
            let monitor = crate::overview::model::monitor_by_name(output);
            if monitor.valid() {
                renderer.damage_box(&monitor.logical_box_minus_reserved());
            }
        }
        for output in card.iter().chain(previous_card.iter()) {
            let monitor = crate::overview::model::monitor_by_name(output);
            if monitor.valid() {
                renderer.damage_monitor(&monitor);
            }
        }
    }

    /// Arms the clock: the next frame while an output animates (at the highest refresh rate among them), else the next
    /// deadline of the overviews' timers, else nothing.
    fn schedule(&self) {
        let timer = self.timer.get();
        if !timer.valid() || G_EVENT_LOOP_MANAGER.try_pin().is_none() {
            return;
        }
        let timeout = {
            let overviews = self.overviews.borrow();
            let frame = overviews
                .outputs
                .keys()
                .filter(|output| overviews.animating(output))
                .map(|output| frame_interval(output))
                .min();
            let theme = self.theme.borrow().deadline();
            match frame {
                Some(frame) => Some(frame),
                None => hyperwm_overview::time::earliest([overviews.next_deadline(), theme])
                    .map(|deadline| deadline.saturating_sub(OverviewManager::now())),
            }
        };
        timer.update_timeout(timeout);
    }
}

impl OverviewManager {
    /// The work areas that show the overview are drawn again (the colours changed).
    fn redraw(&self) {
        self.shown.set(Vec::new());
        self.damage();
    }

    /// The shell handed its theme over (`Host::set_shell_theme`): it replaces the files, whose watcher stops; the
    /// colours follow after the shell's 50 ms debounce, the mode and the icon theme at once.
    pub fn push_shell_theme(&self, theme: ShellTheme) {
        self.theme
            .borrow_mut()
            .set_pushed(theme, OverviewManager::now());
        self.stop_watching();
        self.theme_changed();
    }

    /// The shell went, or never hands its theme over: the theme returns to the shell's files (read anew) and their
    /// watcher. Deferred to the event loop when there is one, so that a shell registered again at once (a restart
    /// after a panic) hands its theme over before the files are read; a push meanwhile keeps the theme on the push.
    pub fn shell_theme_gone(&self) {
        let event_loop = G_EVENT_LOOP_MANAGER.try_pin();
        match event_loop {
            Some(event_loop) => {
                let this = self.this.get();
                event_loop.do_later(move || {
                    if let Some(this) = this.try_pin() {
                        this.read_own_theme();
                    }
                });
            }
            None => self.read_own_theme(),
        }
    }

    /// Ends the push (unless a new one came) and follows the shell's files again.
    fn read_own_theme(&self) {
        if crate::embed::host::pushed_shell_theme().is_some() {
            return;
        }
        self.theme.borrow_mut().end_push(OverviewManager::now());
        self.watch_shell_files();
        self.theme_changed();
    }

    /// The theme's settings changed: the icon theme follows, the work areas are drawn again and the clock is armed
    /// for the `regenerate` timer.
    fn theme_changed(&self) {
        let icon_theme = self.theme.borrow().settings().icon_theme.clone();
        if self.apps.borrow_mut().set_icon_theme(&icon_theme) {
            // The overview's icons are looked up anew with its next model.
            self.schedule_refresh();
        }
        self.redraw();
        self.schedule();
    }

    /// Follows the shell's files with a watcher while the theme reads them and no push lasts (the set is updated
    /// after every reading); its fd and debounce timer go on the compositor's event loop when there is one (tests
    /// call [`OverviewManager::poll_shell_files`]).
    pub fn watch_shell_files(&self) {
        let Some(set) = self.theme.borrow().watch_set() else {
            self.stop_watching();
            return;
        };
        {
            let mut watcher = self.watcher.borrow_mut();
            match watcher.as_mut() {
                Some(w) => {
                    if let Err(e) = w.update(&set) {
                        log!(Err, "overview: cannot watch the shell's settings: {}", e);
                    }
                }
                None => match Watcher::new(&set, Debounce::default()) {
                    Ok(w) => *watcher = Some(w),
                    Err(e) => {
                        log!(Err, "overview: cannot watch the shell's settings: {}", e);
                        return;
                    }
                },
            }
        }
        self.register_watch_sources();
    }

    /// Whether a watcher follows the shell's files (tests).
    pub fn watches_shell_files(&self) -> bool {
        self.watcher.borrow().is_some()
    }

    /// Stops following the shell's files.
    fn stop_watching(&self) {
        for source in self.watch_sources.take() {
            source.remove();
        }
        self.watcher.set(None);
    }

    /// The watcher's debounce timer and fd on the compositor's event loop.
    fn register_watch_sources(&self) {
        if !self.watch_sources.borrow().is_empty() {
            return;
        }
        let Some(event_loop) = G_COMPOSITOR.try_pin().and_then(|c| c.wl_event_loop.get()) else {
            return;
        };
        let watcher = self.watcher.borrow();
        let Some(w) = watcher.as_ref() else {
            return;
        };
        let this = self.this.get();
        let timer = match event_loop.add_timer(move || {
            if let Some(this) = this.try_pin() {
                this.poll_shell_files(Instant::now());
            }
            0
        }) {
            Ok(timer) => timer,
            Err(e) => {
                log!(Err, "overview: cannot watch the shell's settings: {}", e);
                return;
            }
        };
        let this = self.this.get();
        let fd = event_loop.add_fd(w.fd(), FdMask::READABLE, move |_, _| {
            if let Some(this) = this.try_pin() {
                this.poll_shell_files(Instant::now());
            }
            0
        });
        match fd {
            Ok(fd) => self.watch_sources.set(vec![timer, fd]),
            Err(e) => {
                timer.remove();
                log!(Err, "overview: cannot watch the shell's settings: {}", e);
            }
        }
    }

    /// Reads the watcher's events and, once its debounce ended, reads the shell's files again: the mode follows at
    /// once, a changed source (re)starts the theme's `regenerate` timer. True when it read them. The event loop calls
    /// it (fd readable, the debounce timer); tests call it directly.
    pub fn poll_shell_files(&self, now: Instant) -> bool {
        let (trigger, deadline) = {
            let mut watcher = self.watcher.borrow_mut();
            let Some(w) = watcher.as_mut() else {
                return false;
            };
            if let Err(e) = w.on_readable(now) {
                log!(
                    Err,
                    "overview: the watcher of the shell's settings failed: {}",
                    e
                );
            }
            (w.poll(now), w.deadline())
        };
        if let Some(timer) = self.watch_sources.borrow().first() {
            let ms = deadline.map_or(0, |d| {
                let left = d.saturating_duration_since(Instant::now());
                i32::try_from(left.as_millis()).unwrap_or(i32::MAX).max(1)
            });
            let _ = timer.timer_update(ms);
        }
        if trigger.is_none() || self.theme.borrow().is_pushed() {
            return false;
        }
        self.theme.borrow_mut().reload_at(OverviewManager::now());
        self.watch_shell_files();
        self.theme_changed();
        true
    }

    /// The theme's worker wakes the event loop through an eventfd when the colours of a wallpaper are ready.
    pub fn wake_on_theme(&self) {
        let Some(event_loop) = G_COMPOSITOR.try_pin().and_then(|c| c.wl_event_loop.get()) else {
            return;
        };
        let fd = match rustix::event::eventfd(
            0,
            rustix::event::EventfdFlags::CLOEXEC | rustix::event::EventfdFlags::NONBLOCK,
        ) {
            Ok(fd) => Arc::new(fd),
            Err(e) => {
                log!(Err, "overview: no eventfd for the theme's worker: {}", e);
                return;
            }
        };
        let reader = fd.clone();
        let this = self.this.get();
        let source = event_loop.add_fd(fd.as_fd(), FdMask::READABLE, move |_, _| {
            let mut counter = [0u8; 8];
            let _ = rustix::io::read(&*reader, &mut counter);
            if let Some(this) = this.try_pin() {
                let changed = this.theme.borrow_mut().poll();
                if changed {
                    this.redraw();
                }
            }
            0
        });
        match source {
            Ok(source) => {
                self.sources.borrow_mut().push(source);
                let writer: Arc<OwnedFd> = fd;
                self.theme.borrow_mut().set_waker(Some(Arc::new(move || {
                    let _ = rustix::io::write(&*writer, &1u64.to_ne_bytes());
                })));
            }
            Err(e) => log!(Err, "overview: cannot wake for the theme's worker: {}", e),
        }
    }
}

/// The frame interval of `output`: its refresh rate's.
fn frame_interval(output: &str) -> Duration {
    let monitor = crate::overview::model::monitor_by_name(output);
    let rate = monitor
        .try_deref()
        .map(|m| f64::from(m.refresh_rate.get()))
        .unwrap_or(0.0);
    if rate.is_finite() && rate >= 1.0 {
        Duration::from_secs_f64(1.0 / rate)
    } else {
        DEFAULT_FRAME
    }
}

/// The desktop model changed (an event of the bus, a style or an overlay flag of the shell): the overview reads it on
/// the event loop.
pub fn model_changed() {
    if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.schedule_refresh();
    }
}

/// The shell handed its theme over (`Host::set_shell_theme`, contract 1.10): the overview follows it.
pub fn shell_theme_pushed(theme: ShellTheme) {
    if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.push_shell_theme(theme);
    }
}

/// The shell went, or never hands its theme over: the overview reads the shell's files itself.
pub fn shell_theme_gone() {
    if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.shell_theme_gone();
    }
}

/// A monitor's reserved areas were arranged again (`arrange_layers_for_monitor`: a layer surface's exclusive zone, the
/// shell's reserved areas): the overview reads its work areas on the event loop, and takes them when they changed.
pub fn reserved_areas_changed() {
    if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.schedule_model_read();
    }
}

/// A window was mapped (the `openwindow` event): the overview fades out (`Overviews::window_opened`) after the model
/// has the window.
fn window_opened() {
    if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
        mgr.window_opened.set(true);
        mgr.schedule_refresh();
    }
}

/// The session was locked or unlocked: the overview closes at once (the shell's `close_all` on lock) and takes no
/// input while locked; a flush under way takes it in its next round.
fn lock_changed() {
    let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() else {
        return;
    };
    if mgr.flushing.get() {
        mgr.schedule_refresh();
        return;
    }
    crate::overview::input::cancel_press();
    mgr.refresh_model();
    mgr.flush();
}

/// The listeners on the events of the desktop model that the overview reads.
fn model_listeners() -> Vec<ListenerHandle> {
    let bus = bus();
    let ev = &bus.events;
    let mut listeners = vec![
        ev.window.open.listen(|_| window_opened()),
        ev.window.destroy.listen(|_| model_changed()),
        ev.window.close.listen(|_| model_changed()),
        ev.window.active.listen(|_| model_changed()),
        ev.window.title.listen(|_| model_changed()),
        ev.window.class_.listen(|_| model_changed()),
        ev.window.fullscreen.listen(|_| model_changed()),
        ev.window.floating.listen(|_| model_changed()),
        ev.window.update_state.listen(|_| model_changed()),
        ev.window.move_to_workspace.listen(|_| model_changed()),
    ];
    listeners.extend([
        ev.workspace.active.listen(|_| model_changed()),
        ev.workspace.special_active.listen(|_| model_changed()),
        ev.workspace.move_to_monitor.listen(|_| model_changed()),
        ev.workspace.created_late.listen(|_| model_changed()),
        ev.workspace.removed.listen(|_| model_changed()),
        ev.workspace.renamed.listen(|_| model_changed()),
        ev.monitor.added.listen(|_| model_changed()),
        ev.monitor.removed.listen(|_| model_changed()),
        ev.monitor.focused.listen(|_| model_changed()),
        ev.monitor.layout_changed.listen(|_| model_changed()),
        ev.config.reloaded.listen(|_| {
            // HyperTK's service that watches the desktop entries needs its own event loop: they are scanned again
            // with every configuration reload.
            if let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() {
                mgr.apps.borrow_mut().rescan();
            }
            model_changed();
        }),
    ]);
    listeners
}

global!(
    /// The overview's manager (created with HyperWM's managers at startup).
    pub static G_OVERVIEW_MANAGER: OverviewManager
);
