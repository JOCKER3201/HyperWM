// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/navigation/navigation.rs (the window side of `Navigation`: `begin`, `follow`, `finish`
//   with the live tile, `overview_held_back`, `tile_shown`, `target`, the overview distance, the delayed switch
//   `DISPATCH_DELAY_MS` and `pending_dispatch`, the exit animation `EXIT_MS`; and its tests about these)
//   crates/hyper-shell/src/recents/overview_gesture.rs (`OverviewGesture`: begin, update, release, and its test)
//   crates/hyper-shell-logic/src/navigation/gesture.rs (`OverviewAction`, `overview_action`, and its test
//   `overview_actions`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Gesture navigation follows Launcher3's quickstep (AbsSwipeUpHandler, NavBarToHomeTouchController), as the shell's
// files describe it.
//
// PORT: the swipe comes from the compositor's touchscreen recogniser (the bottom edge, hypertk-gestures) instead of
// HyperDE's `bottomswipe` events and the shell's NavigationPull; this module runs its own `NavigationTracker` in the
// output's dp (`offset / px_per_dp`, as the shell fed its own gesture), stalled when the recogniser's pause deadline
// passes, and decides the release with `NavigationState::released` and the overview distance set to the fallback
// distance (docs/OVERVIEW.md section 1 item 7). `OverviewGesture` is gone: the live tile drives the output's
// `Overview` directly (`begin_gesture`, `gesture` + `follow_finger`, `end_gesture`). Actions are `Action`s and
// `Notice::Navigation` (the shell's own reactions: hiding the keyboard, raising home, closing overlays). The handle,
// the dev IPC, the replays and the stale timer stay with the shell.
// PORT: the shell's per-swipe properties live in `Swipe`, which stays after the finger lifts (its `active` turns
// false) as the shell's properties did, while the gesture itself (`Navigation::gesture`, `None` between swipes) is
// `Swipe::tracker` read only while `active`.
// PORT: the shell's `overlayOpenOn(screen)` is "the overview is open there or the shell says one of its overlays is
// open there" (`Host::set_shell_overlay`); `finish`'s "any overlay open" is the overview open anywhere or any output's
// shell overlay. `close_all` closes the overview (the shell closes its own overlays on `Notice::Navigation`).
// PORT: the Home action does nothing in HyperWM: the shell raises or lowers its home screen and closes the overlay it
// shows on `Notice::Navigation { outcome: Home }` (its `toggle_home`, `close_all` when at home); with the live tile the
// overview's own `go_home` runs in `end_gesture`.
// PORT (fleet Overview 2, docs/OVERVIEW.md sections 13.2 item 12 and 14.4.7): the shell's live tile (the running desk
// shrinking as one tile into its place in the carousel) is now the windows' flights. The names stay the shell's
// (`live_tile`, `wants_live_tile`, `tile_shown`), and so do the outcomes, Home, Previous, Next, the 260 ms delay and
// the card; what the swipe drives through the machine's `begin_gesture`, `gesture` + `follow_finger` and `end_gesture` is
// every window of the running desk flying from its place on screen to its cover (position, size and turn) with the
// progress, the rows above and below coming in with the attach progress (the finger has paused once), the resistance
// past the overview point, and the settle into the covers, back to the windows' places or home. The card's overview
// distance is `Overview::drag_length()`, from the screen's bottom edge to the anchor row's selected cover's bottom at
// rest, while the flights follow the finger.
//
// Owner (fleet Overview): unit overview-navigation; docs/OVERVIEW.md section 12. The architect wrote the signatures.
// Owner (fleet Overview 2): unit overview2-navigation; docs/OVERVIEW.md section 14.

//! The window side of gesture navigation: the live tile (the windows' flights to their covers), the outcome's
//! actions, the feedback card.

pub mod card;

use hypertk_gestures::navigation::fallback_distance;
use hypertk_gestures::{NavigationContext, NavigationOutcome, NavigationTracker, Vec2};

use crate::effects::{self, Action, Effect, Notice};
use crate::geometry::Point;
use crate::overview::{Cx, GestureInput, Overview, Phase};
use crate::overviews::Overviews;
use crate::time::{Time, Timer};

pub use card::Card;

/// `DISPATCH_DELAY_MS`: how long a window switch waits for one of the shell's overlays to let go of the keyboard.
pub const DISPATCH_DELAY_MS: u64 = 260;
/// `EXIT_MS`: the card's leaving (0 → 1, OutCubic).
pub const EXIT_MS: f64 = 220.0;

/// What a swipe's outcome does (`gesture::OverviewAction`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OverviewAction {
    OpenOverview,
    /// A swipe up from the overview goes home, which in desktop windowing is the desk the overview was opened from.
    CloseOverview,
    /// The desktop over the windows.
    Home,
    /// The previous or the next window.
    Switch,
    None,
}

/// `gesture::overview_action(outcome, overview_open)`: Home → CloseOverview when open, else Home; Recents →
/// CloseOverview when open, else OpenOverview; Previous and Next → Switch; None → None.
pub fn overview_action(outcome: NavigationOutcome, overview_open: bool) -> OverviewAction {
    match outcome {
        NavigationOutcome::Home => {
            if overview_open {
                OverviewAction::CloseOverview
            } else {
                OverviewAction::Home
            }
        }
        NavigationOutcome::Recents => {
            if overview_open {
                OverviewAction::CloseOverview
            } else {
                OverviewAction::OpenOverview
            }
        }
        NavigationOutcome::Previous | NavigationOutcome::Next => OverviewAction::Switch,
        NavigationOutcome::None => OverviewAction::None,
    }
}

/// What the shell is told of a swipe's `outcome` and its `action` (`Notice::Navigation`): nothing for nothing; the
/// overview for opening or closing it (also a Home swipe from the open overview); home; the previous or the next
/// window.
pub fn notice_outcome(
    outcome: NavigationOutcome,
    action: OverviewAction,
) -> Option<effects::NavigationOutcome> {
    match action {
        OverviewAction::OpenOverview | OverviewAction::CloseOverview => {
            Some(effects::NavigationOutcome::Overview)
        }
        OverviewAction::Home => Some(effects::NavigationOutcome::Home),
        OverviewAction::Switch => Some(if outcome == NavigationOutcome::Previous {
            effects::NavigationOutcome::Previous
        } else {
            effects::NavigationOutcome::Next
        }),
        OverviewAction::None => None,
    }
}

/// The window side of navigation (the shell's `Navigation` without its window and IPC): the swipe, the card, the
/// delayed switch.
#[derive(Debug, Clone)]
pub struct Navigation {
    /// The last swipe: under way while its `active` holds, else what it did; `None` before the first.
    pub swipe: Option<Swipe>,
    /// The feedback card above the finger.
    pub card: Card,
    /// `pendingDispatch`: the window switch that waits for an overlay to let go of the keyboard.
    pub pending_dispatch: Option<Action>,
    /// `dispatchTimer`: `DISPATCH_DELAY_MS`, then `runDispatch()`.
    pub dispatch_timer: Timer,
    /// The values of the shell's `OverviewGesture` singleton (`dx`, `up`, `attached`, `follows`), kept from swipe to
    /// swipe as its props were: the overview's `followFinger()` ran from their change handlers, so only when `begin`
    /// or `update` changed one of them.
    pub overview_gesture: GestureInput,
}

impl Default for Navigation {
    fn default() -> Self {
        Navigation {
            swipe: None,
            card: Card::default(),
            pending_dispatch: None,
            dispatch_timer: Timer::one_shot(DISPATCH_DELAY_MS),
            overview_gesture: GestureInput::default(),
        }
    }
}

impl Navigation {
    /// Whether the card on `output` animates (its exit or its scale), so that the output needs another frame.
    pub fn animating(&self, output: &str) -> bool {
        self.card.output == output
            && (self.card.exit_animation.running() || self.card.scale_animation.running())
    }

    /// `active`: a swipe is under way.
    pub fn active(&self) -> bool {
        self.swipe.as_ref().is_some_and(|swipe| swipe.active)
    }
}

/// One swipe (`Navigation`'s per-swipe properties).
#[derive(Debug, Clone)]
pub struct Swipe {
    /// `screenName`.
    pub output: String,
    /// `originX`, `originY`: where the finger went down, output-local logical.
    pub origin: Point,
    /// `dx`, `dy`: how far it has moved, logical.
    pub offset: Point,
    /// `screenHeight`, `pxPerDp`.
    pub screen_height: f64,
    pub px_per_dp: f64,
    /// `overviewOpen`: the overview was open on the swipe's output when the finger went down.
    pub overview_open: bool,
    /// `wantsLiveTile`: no overlay (overview, shell overlay) was open there at the start, so the running desk's
    /// windows may fly to their covers with this swipe.
    pub wants_live_tile: bool,
    /// `liveTile`: the overview follows this swipe: the running desk's windows fly from their places to their covers
    /// with it (docs/OVERVIEW.md section 13.2 item 12).
    pub live_tile: bool,
    /// `overviewHeldBack`: the flights are wanted but held back while the swipe may still be a quick one home.
    pub held_back: bool,
    /// `tileShown`: the windows' flights follow the finger (or did up to the lift), so the overview shows what the
    /// swipe does and the card stays hidden.
    pub tile_shown: bool,
    /// `target`: what lifting the finger would do now.
    pub target: NavigationOutcome,
    /// The swipe's tracker in the output's dp.
    pub tracker: hypertk_gestures::NavigationTracker,
    /// `active`: the swipe is under way (the shell's `gesture` is not `None`).
    pub active: bool,
}

impl Swipe {
    /// `heightAboveEdge(dy)`: how far above the bottom edge the finger is, dp.
    pub fn height_above_edge(&self, dy: f64) -> f64 {
        (self.screen_height - (self.origin.y + dy)) / self.px_per_dp
    }

    /// `releaseDistance`: `fallbackDistance(screenHeight / pxPerDp) × pxPerDp`, logical.
    pub fn release_distance(&self) -> f64 {
        fallback_distance(self.screen_height / self.px_per_dp) * self.px_per_dp
    }

    /// The release's context: the overview distance is the fallback distance (docs/OVERVIEW.md section 1 item 7),
    /// the overview's state at the start and the screen's height, in dp.
    pub fn context(&self) -> NavigationContext {
        NavigationContext {
            overview_distance_dp: self.release_distance() / self.px_per_dp,
            overview_open: self.overview_open,
            screen_height_dp: self.screen_height / self.px_per_dp,
        }
    }

    /// Feeds the tracker the finger at `offset` (logical) at `now`.
    fn move_to(&mut self, offset: Point, now: Time) {
        let px = self.px_per_dp;
        let height = self.height_above_edge(offset.y);
        self.tracker
            .move_to(now, Vec2::new(offset.x / px, offset.y / px), height);
        self.offset = offset;
    }
}

/// `profile?.pxPerDp || 1`.
fn px_per_dp_or_one(px: f64) -> f64 {
    if px == 0.0 || px.is_nan() { 1.0 } else { px }
}

impl Overviews {
    /// A bottom-edge swipe began on `output` at `origin` (output-local logical; the recogniser's begin).
    pub fn navigation_begin(&mut self, output: &str, origin: Point, now: Time) {
        // Locked, the lock screen has the screen: no gestures behind it.
        if self.shared.locked {
            return;
        }
        let (px_per_dp, screen_height, shell_overlay, home) = match self.outputs.get(output) {
            Some(overview) => (
                px_per_dp_or_one(overview.profile.px_per_dp),
                overview.profile.screen.height,
                overview.shell_overlay_open,
                overview.home,
            ),
            None => (1.0, 0.0, false, false),
        };
        let overview_open = self.shared.recents_screen.as_deref() == Some(output);
        let card = &mut self.navigation.card;
        card.exit_animation.stop();
        card.exit = 0.0;
        // The scale's Behavior is enabled only while active: the reset value is written as it is.
        card.scale_animation.stop();
        card.scale = 1.0;
        self.navigation.swipe = Some(Swipe {
            output: output.to_owned(),
            origin,
            offset: Point::new(0.0, 0.0),
            screen_height,
            px_per_dp,
            overview_open,
            // Over another overlay the swipe only decides; the overview, if it comes, opens by itself. From home
            // neither: the hidden windows come into their covers with the overview's opening (docs/HOME.md section 2.4).
            wants_live_tile: !(overview_open || shell_overlay || home),
            live_tile: false,
            held_back: false,
            tile_shown: false,
            target: NavigationOutcome::None,
            tracker: NavigationTracker::new(),
            active: true,
        });
        self.update_card(now);
    }

    /// The finger moved to `offset` from the origin (logical): `follow`.
    pub fn navigation_move(&mut self, offset: Point, now: Time) {
        if self.shared.locked {
            return;
        }
        let Some(swipe) = self.navigation.swipe.as_mut().filter(|swipe| swipe.active) else {
            return;
        };
        swipe.move_to(offset, now);
        self.follow(now);
    }

    /// The finger rested past the pause timeout (the recogniser's update without motion): `stalled` and `follow`.
    pub fn navigation_stall(&mut self, now: Time) {
        // The shell's stall timer, not one of its events: it runs whether locked or not.
        let Some(swipe) = self.navigation.swipe.as_mut().filter(|swipe| swipe.active) else {
            return;
        };
        swipe.tracker.stalled();
        self.follow(now);
    }

    /// The finger lifted at `offset`: the final move, the release's outcome, the flights' release (they settle into
    /// the covers, back to the windows' places, or home), the action and `Notice::Navigation` for every outcome but
    /// nothing.
    pub fn navigation_end(&mut self, offset: Point, now: Time) {
        if self.shared.locked {
            return;
        }
        let Some(swipe) = self.navigation.swipe.as_mut().filter(|swipe| swipe.active) else {
            return;
        };
        swipe.move_to(offset, now);
        let state = swipe.tracker.state();
        let outcome = state.released(&swipe.context());
        let velocity = -state.velocity_dp_per_ms.y * swipe.px_per_dp;
        self.finish(outcome, velocity, now);
    }

    /// The swipe was cancelled: `finish(None, 0)` without a final move.
    pub fn navigation_cancel(&mut self, now: Time) {
        if self.shared.locked || self.navigation.swipe.is_none() {
            return;
        }
        self.finish(NavigationOutcome::None, 0.0, now);
    }

    /// The navigation's clock: the card's exit and scale, the delayed switch (`Action::FocusLast` or
    /// `Action::CycleNext` 260 ms after an overlay was open).
    pub fn advance_navigation(&mut self, now: Time) {
        if self.navigation.dispatch_timer.fire(now) {
            self.run_dispatch();
        }
        let card = &mut self.navigation.card;
        card.exit_animation.tick(now, &mut card.exit);
        card.scale_animation.tick(now, &mut card.scale);
        self.update_card(now);
    }

    /// The navigation's next timer deadline.
    pub fn navigation_deadline(&self) -> Option<Time> {
        self.navigation.dispatch_timer.deadline()
    }

    /// Whether the navigation card on `output` animates (another frame is needed there).
    pub fn navigation_animating(&self, output: &str) -> bool {
        self.navigation.animating(output)
    }

    /// `follow()`: the windows' flights begin once the swipe is no quick one and follow the finger (the rows above
    /// and below come in once it has paused), and the target and the card follow.
    fn follow(&mut self, now: Time) {
        let Some(swipe) = self.navigation.swipe.as_mut().filter(|swipe| swipe.active) else {
            return;
        };
        let state = swipe.tracker.state();
        let follows = state.follows_overview();
        let wants = swipe.wants_live_tile;
        // The overview comes in once the swipe is no quick one, and then stays.
        let begins = wants && !swipe.live_tile && state.shows_overview;
        if begins {
            swipe.live_tile = true;
        }
        let live = swipe.live_tile;
        swipe.held_back = wants && !live && follows;
        let output = swipe.output.clone();
        let input = GestureInput {
            dx: swipe.offset.x,
            up: 0.0_f64.max(-swipe.offset.y),
            attached: state.ever_paused,
            follows,
        };
        // `followFinger()` is the change handler of the singleton's values: it runs once their changes of this event
        // have settled, and only when `begin` or `update` changed one of them (a prop set to the value it has changes
        // nothing; set away and back within the event it is changed).
        let mut changed = false;
        // `OverviewGesture.begin`: the values reset, then `began` on the swipe's output.
        if begins {
            changed = self.navigation.overview_gesture != GestureInput::default();
            self.navigation.overview_gesture = GestureInput::default();
            self.with_output(&output, now, |overview: &mut Overview, cx: &mut Cx| {
                overview.gesture = GestureInput::default();
                overview.begin_gesture(cx);
            });
        }
        // The overview first: it tells where its place is (overviewDistance, where the card stops: the selected
        // cover's bottom) before the swipe is judged. The windows fly with the finger's rise (`up`) and move sideways
        // with it (`dx`); the other desks' rows come in once the finger has paused, and stay
        // (mHasMotionEverBeenPaused).
        if live {
            changed |= self.navigation.overview_gesture != input;
            self.navigation.overview_gesture = input;
            self.with_output(&output, now, |overview: &mut Overview, cx: &mut Cx| {
                overview.gesture = input;
                if changed {
                    overview.follow_finger(cx);
                }
            });
        }
        if let Some(swipe) = self.navigation.swipe.as_mut() {
            swipe.target = state.predicted(&swipe.context());
            swipe.tile_shown = live && follows;
        }
        self.update_card(now);
    }

    /// `finish(outcome, velocity)`: the finger lifted (velocity: logical px per ms upwards).
    fn finish(&mut self, outcome: NavigationOutcome, velocity: f64, now: Time) {
        let Some(swipe) = self.navigation.swipe.as_mut() else {
            return;
        };
        let live = swipe.live_tile;
        let following = live && swipe.active && swipe.tracker.state().follows_overview();
        swipe.active = false;
        swipe.target = outcome;
        swipe.tile_shown = following
            && matches!(
                outcome,
                NavigationOutcome::Recents | NavigationOutcome::None | NavigationOutcome::Home
            );
        let output = swipe.output.clone();
        let overview_open = swipe.overview_open;
        self.navigation.card.exit_animation.start(1.0);
        // The overview settles first, so that the windows go on from where the finger left them
        // (`OverviewGesture.release` emits `released` on the swipe's output).
        if live {
            self.with_output(&output, now, |overview: &mut Overview, cx: &mut Cx| {
                overview.end_gesture(cx, outcome, velocity);
            });
        }
        let overlay_open = self.shared.recents_screen.is_some()
            || self
                .outputs
                .values()
                .any(|overview| overview.shell_overlay_open);
        let action = overview_action(outcome, overview_open);
        match action {
            OverviewAction::OpenOverview => {
                if self.shared.recents_screen.as_deref() != Some(output.as_str()) {
                    self.shared.toggle_recents(&output);
                }
            }
            OverviewAction::CloseOverview => {
                if self.shared.recents_screen.as_deref() == Some(output.as_str()) {
                    self.shared.close_all();
                }
            }
            // PORT: the shell raises or lowers its home screen on the notice (see the header).
            OverviewAction::Home => {}
            OverviewAction::Switch => {
                // An overlay holding the keyboard keeps the compositor from focusing a window: leave it first.
                self.navigation.pending_dispatch =
                    Some(if outcome == NavigationOutcome::Previous {
                        Action::FocusLast
                    } else {
                        Action::CycleNext
                    });
                if overlay_open {
                    self.shared.close_all();
                    self.navigation.dispatch_timer.restart(now);
                } else {
                    self.run_dispatch();
                }
            }
            OverviewAction::None => {}
        }
        if let Some(swipe) = self.navigation.swipe.as_mut() {
            swipe.live_tile = false;
            swipe.wants_live_tile = false;
            // A quick swipe that went home leaves without a card, as it came; any other shows where it went.
            if outcome != NavigationOutcome::Home {
                swipe.held_back = false;
            }
        }
        // A swipe that does something is Android's back for the on-screen keyboard on its screen, raises or lowers
        // home, closes the shell's overlays: the shell does these on the notice. Only a swipe that springs back is
        // not reported.
        if let Some(outcome) = notice_outcome(outcome, action) {
            self.effects.push(Effect::Notice(Notice::Navigation {
                output: output.clone(),
                outcome,
            }));
        }
        self.after_call(now);
        self.update_card(now);
    }

    /// `runDispatch()`: the pending window switch, if any.
    fn run_dispatch(&mut self) {
        if let Some(action) = self.navigation.pending_dispatch.take() {
            self.effects.push(Effect::Action(action));
        }
    }

    /// The card's state from the swipe, the overview and the time (NavigationView's bindings).
    fn update_card(&mut self, now: Time) {
        let Some(swipe) = self.navigation.swipe.as_ref() else {
            self.navigation.card.shown = false;
            return;
        };
        let overview = self.outputs.get(&swipe.output);
        let px = swipe.px_per_dp;
        let dp = |value: f64| overview.map_or(value * px, |overview| overview.profile.dp(value));
        // `overviewDistance`: `OverviewGesture.length` (the overview's drag length, from the screen's bottom edge to
        // the anchor row's selected cover's bottom at rest, bound while its phase is the gesture) while the windows'
        // flights follow and it is known, else the release distance.
        let length = match overview {
            Some(overview) if swipe.live_tile && overview.phase == Phase::Gesture => {
                overview.drag_length()
            }
            _ => 0.0,
        };
        let overview_distance = if swipe.live_tile && length > 0.0 {
            length
        } else {
            swipe.release_distance()
        };
        // `band`: the room under the work area, never less than 8 dp.
        let band = overview.map_or(dp(card::BAND_MIN_DP), |overview| {
            let area = overview.profile.work_area;
            (overview.profile.screen.height - (area.y + area.height)).max(dp(card::BAND_MIN_DP))
        });
        let up = 0.0_f64.max(-swipe.offset.y);
        let reach = 1.0_f64.min(swipe.offset.x.abs().max(up) / dp(card::REACH_DP));
        let recents_here = self.shared.recents_screen.as_deref() == Some(swipe.output.as_str());
        let card = &mut self.navigation.card;
        let leaving = card.exit_animation.running();
        card.output.clone_from(&swipe.output);
        card.target = swipe.target;
        // The overview, open or with the windows' flights following the finger, shows what the swipe does itself; a
        // swipe up whose overview is held back (it may be a quick one that goes home) shows nothing.
        card.shown =
            (swipe.active || leaving) && !recents_here && !swipe.tile_shown && !swipe.held_back;
        card.finger_x = swipe.origin.x + swipe.offset.x;
        card.up = up;
        card.overview_distance = overview_distance;
        card.band = band;
        card.reach = reach;
        card.exit_x = card::exit_x(swipe.target);
        card.exit_y = card::exit_y(swipe.target);
        card.exit_offset = (
            card.exit_x * card.exit * dp(card::EXIT_SIDEWAYS_DP),
            card.exit_y * card.exit * dp(card::EXIT_DOWN_DP),
        );
        let scale = card::scale_of(swipe.target, card.exit);
        if swipe.active {
            card.scale_animation.behavior_to(now, card.scale, scale);
        } else {
            card.scale_animation.stop();
            card.scale = scale;
        }
    }
}
