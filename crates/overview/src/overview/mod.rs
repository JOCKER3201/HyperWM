// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (`RecentsPhase`, `PointerMode`, `PointerState`, the properties
//   and animations of `RecentsOverview`, `Flight`, `START_DRAG_DISTANCE`, `LONG_PRESS_MS`, the timers)
//   crates/hyper-shell/src/recents/desk_tile.rs (the state of `DeskTile`, as far as a row keeps it: its springs and
//   its dismissal)
//   crates/hyper-shell/src/recents/overview_gesture.rs (the swipe's values the overview follows)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// The overview follows Launcher3's RecentsView, AddDesktopButton, ClearAllButton, AbsSwipeUpHandler and
// TaskViewDragController (AOSP android17-qpr2-release), as the shell's files describe them. The rows, the covers, the
// selection, the window menu, the windows' flights and the second wheel axis are HyperWM's own design
// (docs/OVERVIEW.md section 13), written from that description; nothing of KWin's Cover Switch is used.
//
// PORT: `RecentsOverview`'s reactive properties are plain fields of `Overview`, its memos are fields the machine
// recomputes when its inputs change (overview::derive) or methods; its HyperTK animations are `Tween`s and
// `SpringValue`s and its timers `Timer`s, all stepped by `Overview::advance` with the time (docs/OVERVIEW.md section
// 12.3). What docs/OVERVIEW.md section 1 replaces is gone: the layer window and its margins, the captures, their
// restarts and the revealing, the keyboard interactivity of a layer window, the cancel-long-press dispatch, the shell's
// wheel accumulator and the `OverviewGesture.length` binding. What section 13 replaces is gone: the carousel's tiles
// (`DeskTile`s become `RowState`s with `CoverState`s), its layout result and scroller (the rows' and covers' springs),
// the focus ring (the selection), the wheel's desk switching, the dismissing drag and the throw to close.
//
// Owner (fleet Overview 2): architect (the state, written in full); the impl blocks live in the submodules, each with
// its unit (docs/OVERVIEW.md section 14). A unit that needs another field appends it here with a targeted edit and a
// comment naming the unit.

//! One output's overview: its state, and the machine that drives it (in the submodules).

pub mod derive;
pub mod dismiss;
pub mod keys;
pub mod machine;
pub mod menu;
pub mod pointer;
pub mod row;
pub mod wheel;

use std::collections::BTreeMap;

use crate::anim::{Curve, SpringValue, Tween};
use crate::covers::CoverPose;
use crate::effects::{Action, Effect, Notice};
use crate::geometry::{Point, Rect, Size};
use crate::model::desks::{PendingDesk, Side, Workspace};
use crate::model::entries::{DeskEntry, HiddenWindows, WindowEntry};
use crate::model::ranges::{Range, Ranges};
use crate::model::store::DeskStore;
use crate::motion::{self, Sample};
use crate::profile::Profile;
use crate::rows::RowPlace;
use crate::scene::Transform;
use crate::scene::chrome::ChromeTarget;
use crate::time::{Time, Timer};
use crate::transition;

/// Qt's `startDragDistance` under the QML runtime (Android's TOUCH_SLOP), dp.
pub const START_DRAG_DISTANCE: f64 = 8.0;
/// The long press that picks a window up (ViewConfiguration's 400 ms).
pub const LONG_PRESS_MS: u64 = 400;
/// `home_fade_timer`: `raise::DURATION_MS`, the desktop's raise.
pub const HOME_FADE_MS: u64 = 300;
/// `focus_timer`: the hand-back of the keyboard after the overview is gone.
pub const FOCUS_MS: u64 = 120;
/// `refuse_timer`: dismissed desks whose windows refused to close come back after it.
pub const REFUSE_MS: u64 = 2500;
/// `close_all_timer`: Clear all closes every window after the rows flew off.
pub const CLOSE_ALL_MS: u64 = 300;
/// `wheel_guard`: a wheel axis rests after a step (each axis has its own guard: docs/OVERVIEW.md section 13.2 item 6).
pub const WHEEL_GUARD_MS: u64 = 150;
/// `edge_scroll`: the rows scroll under a carried window near the view's top or bottom edge, every 16 ms.
pub const EDGE_SCROLL_MS: u64 = 16;
/// `hidden_prune`: the hidden windows are pruned every 500 ms while there are any.
pub const HIDDEN_PRUNE_MS: u64 = 500;
/// How long a window moved to another desk stays out of the desk it left, ms.
pub const HIDE_MOVED_MS: f64 = 1000.0;
/// How long a closed window stays out of every desk, ms.
pub const HIDE_CLOSED_MS: f64 = 2500.0;
/// HyperWM's wheel: one step per this many units of libinput's high-resolution wheel, on each axis (docs/OVERVIEW.md
/// section 1 item 6 and section 13.2 item 6).
pub const WHEEL_NOTCH_V120: f64 = 120.0;
/// The window menu's slide out of the selected window's chip, ms (HyperWM's own; tuned by eye once it is drawn).
pub const MENU_SLIDE_MS: f64 = 200.0;
/// The selection's key of the add-desk row (docs/OVERVIEW.md section 13.2 item 8).
pub const ADD_ROW_KEY: &str = "add";

/// `phase`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Phase {
    #[default]
    Closed,
    /// A finger drags the running desk's windows towards their covers.
    Gesture,
    /// After it lifted.
    Settling,
    /// Opening by itself (a key, a gesture binding, the dispatcher).
    Opening,
    Open,
    /// A desk's windows fly from their covers to their places.
    Launching,
    /// A swipe that went home shrinks the running desk's windows over the desktop coming in.
    Homing,
    /// The overview fades out.
    Closing,
}

impl Phase {
    /// The shell's name: "closed", "gesture", "settling", "opening", "open", "launching", "homing", "closing".
    pub fn name(self) -> &'static str {
        match self {
            Phase::Closed => "closed",
            Phase::Gesture => "gesture",
            Phase::Settling => "settling",
            Phase::Opening => "opening",
            Phase::Open => "open",
            Phase::Launching => "launching",
            Phase::Homing => "homing",
            Phase::Closing => "closing",
        }
    }
}

/// Who has the keyboard (the shell's layer keyboard interactivity, docs/OVERVIEW.md section 1 item 3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum KeyboardMode {
    /// The overview does not want it.
    #[default]
    None,
    /// The overview lets clients have it; it hands it back itself (the focus timer).
    OnDemand,
    /// The overview is the keyboard focus target: no client has the keyboard.
    Exclusive,
}

/// `pointerState.mode`, with the touch axis lock of docs/OVERVIEW.md section 13.2 item 5.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PointerMode {
    /// The press has not moved past the slop yet.
    #[default]
    Undecided,
    /// A finger's drag locked to the vertical axis: it scrolls the rows (desks).
    ScrollRows,
    /// A finger's drag locked to the horizontal axis: it scrolls the pressed row's covers (windows).
    ScrollCovers,
    /// A mouse's drag that is no window's.
    None,
    /// A window is picked up.
    Carry,
}

/// `pointerState`: a finger or a mouse button down on the overview (positions in the view: the work area, origin at
/// its top-left).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct PointerState {
    pub start_x: f64,
    pub start_y: f64,
    /// The rows' scroll (`Overview::rows_scroll`, row units) when the press began.
    pub start_rows: f64,
    /// The pressed row's cover scroll (`RowState::scroll`, cover units) when the press began.
    pub start_covers: f64,
    /// The row under the press: a desk index, -1 the add-desk row; `None` for none.
    pub pressed_row: Option<i64>,
    /// The cover under the press: its index in the pressed row's `covers`; `None` for none.
    pub pressed_cover: Option<usize>,
    /// `pressedWindow`: the window of that cover, "" for none.
    pub pressed_window: String,
    /// `finger`: a finger's or a pen's press (a mouse only clicks and carries windows).
    pub finger: bool,
    pub mode: PointerMode,
    /// `carriedFrom`: the carried window's desk index, -1 for none.
    pub carried_from: i64,
    /// `carried`: the carried window's address, "" for none.
    pub carried: String,
    /// Where the press holds the carried copy (from its top-left corner) and the copy's size.
    pub grip: Point,
    pub carried_size: Size,
    /// The pointer's position while carrying.
    pub position: Point,
    /// The row (a desk index) the carried window would go to; `None` for none.
    pub drop_row: Option<i64>,
    /// `tracking`: a press this pointer took (one ignored while blocked moves and lifts for nothing).
    pub tracking: bool,
    /// The press stopped the moving rows or covers; its lift only stops them.
    pub caught: bool,
    /// The last 12 samples (t in ms).
    pub samples: Vec<Sample>,
}

/// The swipe's values the overview follows while a navigation swipe drives it (`OverviewGesture`'s `dx`, `up`,
/// `attached`, `follows` for this output), logical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct GestureInput {
    pub dx: f64,
    pub up: f64,
    pub attached: bool,
    pub follows: bool,
}

/// A window flying from its cover to another row after "Move to desktop" (docs/OVERVIEW.md section 13.2 item 2), on
/// `carryFlight`'s animations (`flight_fraction` 0 → 1 over 250 ms OutCubic beside `flight_fade` 1 → 0 over 250 ms
/// InCubic into `copy_fade`); `land()` moves it at the end. The machine keeps `pose` and `transform` current on every
/// step; the scene draws the window there.
#[derive(Clone, Debug, PartialEq)]
pub struct Flight {
    pub address: String,
    /// The desk it goes to (a pending desk for "New desktop").
    pub desk: DeskEntry,
    /// The key of the desk it left.
    pub from: String,
    /// The cover's face size.
    pub face: Size,
    /// Its pose in the view when it took off, and where it lands.
    pub from_pose: CoverPose,
    pub to_pose: CoverPose,
    /// Its pose now (`from_pose` towards `to_pose` by `flight_fraction`).
    pub pose: CoverPose,
    /// Face-local to view coordinates now.
    pub transform: Transform,
}

/// The stages of `addFade`: pause 33 ms, `add_alpha` → 0 over 50 ms, `create_desk()`, pause 33 ms, `add_alpha` → 1
/// over 50 ms.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AddFadeStage {
    #[default]
    Idle,
    PauseOut,
    FadeOut,
    PauseIn,
    FadeIn,
}

/// The add-desk row's fade (`addFade`, a SequentialAnimation), stepped by its owner (overview-input).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AddFade {
    pub stage: AddFadeStage,
    /// When the current stage started (taken at its first tick, as HyperTK's animations).
    pub stage_start: Option<Time>,
    /// The fades of `add_alpha`.
    pub fade_out: Tween,
    pub fade_in: Tween,
}

impl Default for AddFade {
    fn default() -> Self {
        AddFade {
            stage: AddFadeStage::Idle,
            stage_start: None,
            fade_out: Tween::new(50.0, Curve::Linear),
            fade_in: Tween::new(50.0, Curve::Linear),
        }
    }
}

impl AddFade {
    /// Whether it runs.
    pub fn running(&self) -> bool {
        self.stage != AddFadeStage::Idle
    }
}

/// The animations of the overview, each on one value of `Overview` (named after it).
#[derive(Clone, Debug, PartialEq)]
pub struct Animations {
    /// `settle_animation`: `progress`, `shift` and `resist` together (`run_settle`); `settled()` at its end. The
    /// windows' flights follow `progress` (docs/OVERVIEW.md section 13.2 item 12).
    pub settle_progress: Tween,
    pub settle_shift: Tween,
    pub settle_resist: Tween,
    /// `attach_animation`: 300 ms InOutSine, restarted by `attach_to`; the rows above and below come in with it.
    pub attach: Tween,
    /// `chrome_animation`: 150 ms Linear to 1.
    pub chrome: Tween,
    /// `home_shrink`: `resist` → 1, 200 ms OutCubic.
    pub home_shrink: Tween,
    /// `fade_animation`: `content_opacity` 1 → 0, 200 ms InCubic; `finish_hide()` at its end.
    pub fade: Tween,
    /// `addFade`.
    pub add_fade: AddFade,
    /// The move flight (`Flight`): `flight_fraction` 0 → 1 (250 ms OutCubic) beside `copy_fade` 1 → 0 (250 ms
    /// InCubic); `land()` at its end.
    pub flight_fraction: Tween,
    pub flight_fade: Tween,
    /// `lift_animation`: 0 → 1, 150 ms OutCubic.
    pub lift: Tween,
    /// The Behaviors of the scrim's opacity (0 or 0.45) and of the carried copy's shrink (1 or 0.55): 200 ms OutCubic.
    pub scrim: Tween,
    pub shrink: Tween,
    /// The window menu's slide (`MenuState::slide` 0 ↔ 1): `MENU_SLIDE_MS` OutCubic, a Behavior.
    pub menu: Tween,
}

impl Default for Animations {
    fn default() -> Self {
        Animations {
            settle_progress: Tween::new(0.0, Curve::Linear),
            settle_shift: Tween::new(0.0, Curve::Linear),
            settle_resist: Tween::new(0.0, Curve::Linear),
            attach: Tween::new(transition::ATTACH_DURATION, Curve::InOutSine),
            chrome: Tween::new(150.0, Curve::Linear),
            home_shrink: Tween::new(200.0, Curve::OutCubic),
            fade: Tween::new(200.0, Curve::InCubic).with_from(1.0),
            add_fade: AddFade::default(),
            flight_fraction: Tween::new(250.0, Curve::OutCubic).with_from(0.0),
            flight_fade: Tween::new(250.0, Curve::InCubic).with_from(1.0),
            lift: Tween::new(150.0, Curve::OutCubic).with_from(0.0),
            scrim: Tween::new(200.0, Curve::OutCubic),
            shrink: Tween::new(200.0, Curve::OutCubic),
            menu: Tween::new(MENU_SLIDE_MS, Curve::OutCubic),
        }
    }
}

/// The timers of the overview.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timers {
    pub long_press: Timer,
    pub home_fade: Timer,
    pub focus: Timer,
    pub refuse: Timer,
    pub close_all: Timer,
    /// The vertical wheel axis's guard (desks).
    pub wheel_guard: Timer,
    /// The horizontal wheel axis's guard (windows).
    pub cover_wheel_guard: Timer,
    /// Runs while `edge_direction() != 0` (the owner keeps it so).
    pub edge_scroll: Timer,
    /// Runs while the hidden windows are not empty (the owner keeps it so).
    pub hidden_prune: Timer,
}

impl Default for Timers {
    fn default() -> Self {
        Timers {
            long_press: Timer::one_shot(LONG_PRESS_MS),
            home_fade: Timer::one_shot(HOME_FADE_MS),
            focus: Timer::one_shot(FOCUS_MS),
            refuse: Timer::one_shot(REFUSE_MS),
            close_all: Timer::one_shot(CLOSE_ALL_MS),
            wheel_guard: Timer::one_shot(WHEEL_GUARD_MS),
            cover_wheel_guard: Timer::one_shot(WHEEL_GUARD_MS),
            edge_scroll: Timer::repeating(EDGE_SCROLL_MS),
            hidden_prune: Timer::repeating(HIDDEN_PRUNE_MS),
        }
    }
}

/// HyperWM's wheel on one axis (docs/OVERVIEW.md section 1 item 6, section 13.2 item 6): the high-resolution units
/// summed while the direction stays.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct WheelState {
    /// The units summed so far in `direction`.
    pub sum: f64,
    /// The direction of the sum: 1, -1, or 0 before any.
    pub direction: i8,
}

/// What the pointer hovers, for the chrome and the cursor; set by overview-input at every event of a hovering device
/// (a mouse, a touchpad or a pen, pressed or not). Only the chrome hovers (docs/OVERVIEW.md section 14): the selected
/// cover (its chip and close button show their hover tints) and the buttons.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HoverState {
    /// A mouse or touchpad pointer is over the selected cover.
    pub selected_cover: bool,
    /// The buttons whose hover areas held the pointer (visible and enabled then), topmost first.
    pub targets: Vec<ChromeTarget>,
}

/// One window's cover in its row. `pose`, `transform` and `visible` are recomputed by the machine on every step
/// (`Overview::update_rows`); input hit-tests through `transform`, the scene draws through it.
#[derive(Clone, Debug, PartialEq)]
pub struct CoverState {
    /// The window's address.
    pub address: String,
    /// The index of its window entry in its row's `desk.windows`.
    pub entry: usize,
    /// The cover's face: the window's size fitted into the selected cover's box (`covers::face_size`); face-local
    /// coordinates are `(0, 0, face.width, face.height)`.
    pub face: Size,
    /// Where it is now, in row-local coordinates (the view's, as if its row were the selected one): its rest pose in
    /// the row (`covers::rest_pose`), or its flight's while the windows fly (`flight`).
    pub pose: CoverPose,
    /// Face-local to view coordinates now: the row's transform after the pose's (`covers::pose_transform`, with the
    /// perspective).
    pub transform: Transform,
    /// Drawn and hit: inside the work area (`covers::shown`), not carried, not hidden, not flying away.
    pub visible: bool,
}

/// One desk's row (a `DeskTile` as far as it stays): its desk, its covers in the row's window order
/// (docs/OVERVIEW.md section 13.2 item 3), its horizontal scroll, its springs, and where it is drawn now. Kept by desk
/// key as the tiles were; `place` and the covers are recomputed by the machine on every step (`update_rows`).
#[derive(Clone, Debug, PartialEq)]
pub struct RowState {
    /// The desk's key.
    pub key: String,
    /// Its index in `Overview::desks` (the rows stack by it: a higher index is a lower number, above).
    pub index: usize,
    pub desk: DeskEntry,
    /// The covers, left to right.
    pub covers: Vec<CoverState>,
    /// The horizontal scroll: the fractional cover index that faces the viewer in the middle (`motion::SCROLL`, cover
    /// units, threshold `motion::SCROLL_INDEX_THRESHOLD`).
    pub scroll: SpringValue,
    /// The dismiss offset (`motion::DISMISS`), x, view pixels: a dismissed row slides out to the left.
    pub dismiss_spring: SpringValue,
    /// The spring-in offset of a new desk's row (`motion::NEW_DESK`), x, view pixels.
    pub spawn_spring: SpringValue,
    /// Where it is drawn now (`rows::row_place` with the transition, the dismiss and the spawn applied).
    pub place: RowPlace,
    /// The carried window would go to this row.
    pub drop_target: bool,
    /// Dismissed: flying off, takes no presses.
    pub committed: bool,
    /// Past its dismiss length once (`dismissed` emitted).
    pub gone: bool,
    /// The selected cover's index at the last `update_rows`, `None` without covers: the machine's memo for the
    /// selection's following rules (overview2-machine).
    pub selected: Option<usize>,
}

impl RowState {
    /// A row for `desk` at `index`, with no covers yet (the machine's `sync_rows` makes them), its springs at rest.
    pub fn new(key: String, index: usize, desk: DeskEntry) -> RowState {
        let mut scroll = SpringValue::with(motion::SCROLL);
        scroll.threshold = motion::SCROLL_INDEX_THRESHOLD;
        RowState {
            key,
            index,
            desk,
            covers: Vec::new(),
            scroll,
            dismiss_spring: SpringValue::with(motion::DISMISS),
            spawn_spring: SpringValue::with(motion::NEW_DESK),
            place: RowPlace::default(),
            drop_target: false,
            committed: false,
            gone: false,
            selected: None,
        }
    }
}

/// The selection (docs/OVERVIEW.md sections 13.1 items 2 to 4 and 13.2 items 3 and 8): the selected row, and every
/// row's selected cover. Kept by key, so that it survives the desks being made again; the machine's following rules
/// resolve it (`Overview::selected_row`, `Overview::selected_cover`).
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Selection {
    /// The selected row: a desk's key, or [`ADD_ROW_KEY`] for the add-desk row; "" for the running desk's.
    pub row: String,
    /// Each row's selected window, by desk key. A row without an entry selects its desk's most recently focused
    /// window (`entries::recent_window_on`), else its first cover.
    pub covers: BTreeMap<String, String>,
}

/// The anchor row frozen when a launch begins: the launch flies its windows from where their covers were, as the
/// tiles froze `frozenAnchor`. The row's place and its covers' poses (row-local) by address.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct FrozenRow {
    /// The row's desk key.
    pub key: String,
    pub place: RowPlace,
    pub covers: Vec<(String, CoverPose)>,
}

/// Which of the window menu's lists shows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MenuLevel {
    /// Closed.
    #[default]
    Closed,
    /// The window's entries: "Move to desktop", "Fullscreen", "Kill".
    Main,
    /// "Move to desktop"'s list: the monitor's desks by their labels, then "New desktop".
    Desks,
}

/// An entry of the window menu (docs/OVERVIEW.md section 13.2 item 2; more entries only when the owner asks).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum MenuEntry {
    /// "Move to desktop": opens the desks' list.
    MoveToDesktop,
    /// One of the monitor's desks other than the window's, by key, with its label (`entries::desk_label`).
    Desk { key: String, label: String },
    /// "New desktop": a new desk from the desk model's numbers (a pending desk), the window moved there.
    NewDesktop,
    /// "Fullscreen": the overview launches the window, which then goes fullscreen.
    Fullscreen,
    /// "Kill": the window's process is killed (SIGKILL), for a window that does not close.
    Kill,
}

/// The window menu of the selected window (docs/OVERVIEW.md sections 13.1 item 5 and 13.2 items 1, 2 and 7): it slides
/// out from the window chip at the selected cover's top-left corner.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct MenuState {
    /// The window it belongs to, "" while closed.
    pub address: String,
    /// The desk key of that window's row.
    pub row: String,
    pub level: MenuLevel,
    /// The entry the keys are on (Up, Down, Return), an index into `Overview::menu_entries()`.
    pub focus: usize,
    /// Opened by a key: the keyboard focus shows on `focus`.
    pub keyboard: bool,
    /// The slide: 0 in, 1 out (`anims.menu`).
    pub slide: f64,
}

impl MenuState {
    /// Whether it is open (it may still be sliding).
    pub fn open(&self) -> bool {
        self.level != MenuLevel::Closed
    }
}

/// What every output's overview shares: the shell's state as far as the overview uses it (`ShellState`'s
/// `recents_screen`, `locked`, `close_all`, `toggle_recents`), the store of pending desks, every monitor's workspaces
/// and ranges, and the store's resolution.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Shared {
    pub store: DeskStore,
    /// `ShellState.recentsScreen`: the output whose overview is open, if any.
    pub recents_screen: Option<String>,
    /// `ShellState.locked`.
    pub locked: bool,
    /// The focused monitor.
    pub focused_monitor: Option<String>,
    /// Every monitor's workspaces (`workspaceList`).
    pub workspaces: Vec<Workspace>,
    /// The monitors' desk ranges (`WorkspaceRules`).
    pub ranges: Ranges,
    /// `resolvedDesks`: `store.resolved(workspaces, ranges)`, recomputed by [`Shared::resolve`].
    pub resolved: BTreeMap<String, Vec<PendingDesk>>,
    /// HyperWM's home hand-over (docs/HOME.md section 7): the compositor sends the windows under the desktop itself, so
    /// a swipe that goes home leaves the windows where its flights carried them (`home_from`) and the overview hides at
    /// once instead of shrinking the running desk and fading out. Off, `go_home` is the shell's (the ported behaviour).
    pub home_hand_over: bool,
    /// Where a swipe that went home left the windows, by output: each window's address and the bounding box of its
    /// cover, output-local logical. The compositor takes it with the navigation's Home outcome.
    pub home_from: Vec<(String, Vec<(String, Rect)>)>,
}

impl Shared {
    /// `toggleRecents(screen)`: refused while locked; everything closes; then it opens on `screen` unless it was open
    /// there.
    pub fn toggle_recents(&mut self, screen: &str) {
        if self.locked {
            return;
        }
        let open = self.recents_screen.as_deref() != Some(screen);
        self.close_all();
        if open {
            self.recents_screen = Some(screen.to_owned());
        }
    }

    /// `closeAll()` as far as the overview is concerned: no overview is open (the shell closes its own overlays on
    /// [`Notice::Opened`]).
    pub fn close_all(&mut self) {
        self.recents_screen = None;
    }

    /// The range of `monitor`, if it has one (`WorkspaceRules::range`).
    pub fn range(&self, monitor: &str) -> Option<Range> {
        self.ranges.get(monitor).copied()
    }

    /// Recomputes `resolved` from the store, the workspaces and the ranges.
    pub fn resolve(&mut self) {
        self.resolved = self.store.resolved(&self.workspaces, &self.ranges);
    }

    /// `allPending()`.
    pub fn all_pending(&self) -> Vec<PendingDesk> {
        DeskStore::all_pending(&self.resolved)
    }
}

/// The context of every call into an `Overview`: the time, what the outputs share, and where effects go.
pub struct Cx<'a> {
    pub now: Time,
    pub shared: &'a mut Shared,
    pub effects: &'a mut Vec<Effect>,
}

impl Cx<'_> {
    /// Queues a call on the desktop model.
    pub fn action(&mut self, action: Action) {
        self.effects.push(Effect::Action(action));
    }

    /// Queues an event for the shell.
    pub fn notice(&mut self, notice: Notice) {
        self.effects.push(Effect::Notice(notice));
    }
}

/// One output's overview (`RecentsOverview`, redesigned by docs/OVERVIEW.md section 13).
#[derive(Clone, Debug, PartialEq)]
pub struct Overview {
    /// `screenName`: the output's name.
    pub output: String,
    /// The output's profile (size, scale, density, work area, frame radius, touch first).
    pub profile: Profile,
    /// The output's top-left corner, global logical.
    pub origin: Point,
    /// `open`: `ShellState.recentsScreen === screenName` (kept by `Overviews`, which calls `open_changed`).
    pub open: bool,
    /// `windowRadius`: `decoration:rounding` when known, else `dp×16`; the covers' rounding.
    pub window_radius: f64,
    /// `activeWorkspaceId`: the monitor's active workspace, -1 for none.
    pub active_workspace_id: i64,
    /// Whether the shell shows one of its overlays on this output.
    pub shell_overlay_open: bool,
    /// Whether the output is home (`MonitorInfo::home`).
    pub home: bool,
    /// `windowList`.
    pub window_list: Vec<WindowEntry>,
    /// The tiled layouts' own window order per workspace (`Model::window_order`, docs/OVERVIEW.md section 13.2 item
    /// 3), for the rows' cover order.
    pub window_order: BTreeMap<i64, Vec<String>>,
    /// `pending`: the resolved pending desks of this output.
    pub pending: Vec<PendingDesk>,
    /// `allPending()`: every output's.
    pub all_pending: Vec<PendingDesk>,
    /// `deskRange`.
    pub desk_range: Option<Range>,
    /// `dismissedDesks`.
    pub dismissed_desks: Vec<String>,
    /// `desks`: one row each, by index (a higher index is a lower number and stands above).
    pub desks: Vec<DeskEntry>,
    /// `currentIndex`: the running desk's index.
    pub current_index: usize,
    /// `clearAllSize`: the label's implicit width + dp×48, by dp×48 (touch first) or dp×40.
    pub clear_all_size: Size,
    /// `rightDeskId`, `leftDeskId`: the numbers the add-desk row can make, 0 for none (`Overview::add_desk_side`).
    pub right_desk_id: i64,
    pub left_desk_id: i64,
    pub phase: Phase,
    /// The anchor row: the row whose windows fly (the running desk while a swipe or the opening runs, the launched
    /// desk while launching), by key and number.
    pub anchor_key: String,
    pub anchor_id: i64,
    /// The anchor row frozen at a launch's start.
    pub frozen: Option<FrozenRow>,
    /// The selection follows the running desk (from `reset_state` until the overview settles).
    pub follow_current: bool,
    /// How far the anchor row's windows are from their places (0) to their covers (1); past 1 the overview follows the
    /// finger with resistance.
    pub progress: f64,
    pub resist: f64,
    /// How far the rows above and below the anchor row have come in (0 out of the view, 1 at their places).
    pub attach: f64,
    pub shift: f64,
    pub chrome: f64,
    pub content_opacity: f64,
    /// `hiddenWindows`.
    pub hidden_windows: HiddenWindows,
    pub launch_workspace: i64,
    pub launch_window: String,
    /// The launched window goes fullscreen when it gets the keyboard (the window menu's "Fullscreen").
    pub launch_fullscreen: bool,
    pub launch_pending: Option<PendingDesk>,
    pub hand_back_on_demand: bool,
    pub moved_windows: bool,
    /// The wheel's vertical axis (desks) and horizontal axis (windows), each summed on its own.
    pub wheel_rows: WheelState,
    pub wheel_covers: WheelState,
    pub clearing: bool,
    /// A new desk's row with this key springs in when it is made.
    pub spawn_key: String,
    /// The side whose number the add-desk row makes while its fade runs.
    pub adding_side: Option<Side>,
    pub add_alpha: f64,
    /// The swipe's values while a navigation swipe drives the overview.
    pub gesture: GestureInput,
    /// `pointerState`.
    pub pointer: PointerState,
    /// The rows' scroll: the fractional row index in the middle of the view (`motion::SCROLL`, row units, threshold
    /// `motion::SCROLL_INDEX_THRESHOLD`).
    pub rows_scroll: SpringValue,
    /// The rows, in the desks' order.
    pub rows: Vec<RowState>,
    /// The add-desk row's place (index -1, below index 0) with the transition applied as to the rows beside the anchor
    /// row (the entry, the shift, the resistance), while it shows (`add_desk_side()` is `Some` and there are desks);
    /// recomputed by the machine on every step (overview2-machine).
    pub add_row: Option<RowPlace>,
    pub selection: Selection,
    /// The selected row's index at the last `update_rows`: a gone desk's row gives way to the row that takes this
    /// index (overview2-machine's memo for the selection's following rules).
    pub last_selected_row: i64,
    pub menu: MenuState,
    pub hover: HoverState,
    /// The carried copy: `lift`, `copy_fade`, `shrink`, and the scrim's opacity.
    pub lift: f64,
    pub copy_fade: f64,
    pub shrink: f64,
    pub scrim: f64,
    /// The move flight, while a window flies to another row.
    pub flight: Option<Flight>,
    pub flight_fraction: f64,
    pub anims: Animations,
    pub timers: Timers,
    /// HyperWM: `Notice::Opened` was sent for this showing (a `Notice::Closed` follows when it is gone).
    pub announced_open: bool,
    /// HyperWM: `ShellState::leave_home` was asked during this showing (`Notice::Closed { launched }`).
    pub left_home: bool,
    /// `workspaceList` as this overview last saw it (overview-machine: its change runs `drop_opened_desks`).
    pub workspace_list: Vec<Workspace>,
    /// HyperWM: `open` at the last `announce` (overview-machine: `Notice::Opened` when it turns true).
    pub was_open: bool,
    /// The press a button's TapHandler holds (overview-input: buttons take presses before the pointer area).
    pub chrome_press: Option<pointer::ChromePress>,
    /// The device of the press under way (a mouse's, a touchpad's or a pen's press moves the hover as well, as HyperTK
    /// updates it at every event of a hovering device).
    pub press_device: Option<crate::input::PointerDevice>,
}

impl Overview {
    /// The overview of `output`, closed, with nothing in it yet (the first `update_model` fills it).
    pub fn new(output: &str) -> Overview {
        let mut rows_scroll = SpringValue::with(motion::SCROLL);
        rows_scroll.threshold = motion::SCROLL_INDEX_THRESHOLD;
        Overview {
            output: output.to_owned(),
            profile: Profile::default(),
            origin: Point::default(),
            open: false,
            window_radius: 16.0,
            active_workspace_id: -1,
            shell_overlay_open: false,
            home: false,
            window_list: Vec::new(),
            window_order: BTreeMap::new(),
            pending: Vec::new(),
            all_pending: Vec::new(),
            desk_range: None,
            dismissed_desks: Vec::new(),
            desks: Vec::new(),
            current_index: 0,
            clear_all_size: Size::default(),
            right_desk_id: 0,
            left_desk_id: 0,
            phase: Phase::Closed,
            anchor_key: String::new(),
            anchor_id: 0,
            frozen: None,
            follow_current: false,
            progress: 0.0,
            resist: 0.0,
            attach: 1.0,
            shift: 0.0,
            chrome: 0.0,
            content_opacity: 1.0,
            hidden_windows: HiddenWindows::default(),
            launch_workspace: 0,
            launch_window: String::new(),
            launch_fullscreen: false,
            launch_pending: None,
            hand_back_on_demand: false,
            moved_windows: false,
            wheel_rows: WheelState::default(),
            wheel_covers: WheelState::default(),
            clearing: false,
            spawn_key: String::new(),
            adding_side: None,
            add_alpha: 1.0,
            gesture: GestureInput::default(),
            pointer: PointerState {
                finger: true,
                carried_from: -1,
                ..PointerState::default()
            },
            rows_scroll,
            rows: Vec::new(),
            add_row: None,
            selection: Selection::default(),
            last_selected_row: 0,
            menu: MenuState::default(),
            hover: HoverState::default(),
            lift: 0.0,
            copy_fade: 1.0,
            shrink: 1.0,
            scrim: 0.0,
            flight: None,
            flight_fraction: 0.0,
            anims: Animations::default(),
            timers: Timers::default(),
            announced_open: false,
            left_home: false,
            workspace_list: Vec::new(),
            was_open: false,
            chrome_press: None,
            press_device: None,
        }
    }

    /// The view: the work area's size (the shell's window size).
    pub fn view(&self) -> Size {
        self.profile.work_area.size()
    }

    /// The work area, output-local logical (the view's place on the output).
    pub fn area(&self) -> crate::geometry::Rect {
        self.profile.work_area
    }

    /// `dp`: the output's pixels per dp.
    pub fn dp(&self) -> f64 {
        self.profile.px_per_dp
    }
}
