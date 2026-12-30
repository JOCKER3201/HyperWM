// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/navigation/navigation_window.rs (the card: `shows_card`, `card_x`, `card_y`, `reach`,
//   opacity, scale with its 160 ms OutBack Behavior, the exit offsets, `card_room`; and its tests
//   `the_card_is_hidden_while_the_overview_is_held_back`,
//   `the_card_follows_the_finger_clamped_and_rises_to_the_overview_point`, `the_card_leaves_sideways_or_down`)
//   crates/hyper-shell/src/navigation/navigation.rs (`icon_of`, `label_of`: the card's icons and texts, and its test
//   `names_icons_and_labels_are_the_qml_texts`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the card is state here; overview::scene draws it (scene::card) over everything on its output, where the
// shell's navigation window was an overlay layer anchored to the bottom. Its coordinates are the output's: `card_y`'s
// window height is the output's height and `band` is the room below the work area (at least 8 dp, as the shell's
// `max(bottomBand, dp(8))`), so the card stands where the shell's window put it; the window's own height (`cardRoom`)
// is gone with the window. The handle stays with the shell.
//
// Owner (fleet Overview): unit overview-navigation; docs/OVERVIEW.md section 12. The architect wrote the type.
// Owner (fleet Overview 2): unit overview2-navigation; docs/OVERVIEW.md section 14 (the card stays; its overview
// distance is the selected cover's bottom while the windows' flights follow the finger).

//! The feedback card above the finger.

use hypertk_gestures::NavigationOutcome;

use crate::anim::{Curve, Tween};

/// `SCALE_MS`: the card's scale Behavior while active.
pub const SCALE_MS: f64 = 160.0;

/// The card's state on the swipe's output.
#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    /// The output it shows on, "" for none.
    pub output: String,
    /// `showsCard`.
    pub shown: bool,
    /// `target`: icon, label and colour follow it.
    pub target: NavigationOutcome,
    /// `exit`: 0 to 1 while it leaves.
    pub exit: f64,
    /// `exitAnimation` (220 ms OutCubic from 0).
    pub exit_animation: Tween,
    /// The scale and its Behavior (160 ms OutBack, enabled while active).
    pub scale: f64,
    pub scale_animation: Tween,
    /// `originX + dx`: the finger's x, output-local logical (the card's width is measured by scene::card, which places
    /// it with `card_x`).
    pub finger_x: f64,
    /// `up`: how far the finger rose, logical.
    pub up: f64,
    /// `overviewDistance`: the overview's drag length (from the screen's bottom edge to the anchor row's selected
    /// cover's bottom at rest) while the windows' flights follow the finger and it is known, else the fallback
    /// distance, logical.
    pub overview_distance: f64,
    /// `band`: the room under the card's window band (the output's height below the work area), logical.
    pub band: f64,
    /// `reach`: `min(1, max(|dx|, up) / dp(48))`; the opacity is `reach × (1 − exit)`.
    pub reach: f64,
    /// The exit's direction: x −1/0/1 (96 dp sideways for Previous and Next), y 0/1 (64 dp down for None).
    pub exit_x: f64,
    pub exit_y: f64,
    /// The `Translate` of the exit, logical: `(exit_x × exit × dp(96), exit_y × exit × dp(64))`, added to `card_x` and
    /// `card_y` (the translation is non-zero only for targets whose scale is 1).
    pub exit_offset: (f64, f64),
}

impl Default for Card {
    fn default() -> Self {
        Card {
            output: String::new(),
            shown: false,
            target: NavigationOutcome::None,
            exit: 0.0,
            exit_animation: Tween::new(super::EXIT_MS, Curve::OutCubic).with_from(0.0),
            scale: 1.0,
            scale_animation: Tween::new(SCALE_MS, Curve::OUT_BACK),
            finger_x: 0.0,
            up: 0.0,
            overview_distance: 0.0,
            band: 0.0,
            reach: 0.0,
            exit_x: 0.0,
            exit_y: 0.0,
            exit_offset: (0.0, 0.0),
        }
    }
}

impl Card {
    /// `cardHolder.opacity`: `reach × (1 − exit)`.
    pub fn opacity(&self) -> f64 {
        self.reach * (1.0 - self.exit)
    }
}

/// The card's height, dp (`card.height: dp(56)`; its radius is half of it).
pub const HEIGHT_DP: f64 = 56.0;
/// The card's least width, dp (`max(dp(72), row + dp(40))`).
pub const MIN_WIDTH_DP: f64 = 72.0;
/// The room around the row inside the card, dp.
pub const PADDING_DP: f64 = 40.0;
/// The row's spacing between the icon and the label, dp.
pub const SPACING_DP: f64 = 8.0;
/// The icon's size, dp.
pub const ICON_DP: f64 = 24.0;
/// The label's pixel size, dp.
pub const LABEL_DP: f64 = 16.0;
/// The margin to the output's sides (`card_x`), dp.
pub const MARGIN_DP: f64 = 16.0;
/// The gap above the band (`card_y`), dp.
pub const GAP_DP: f64 = 24.0;
/// The least band under the card, dp (`max(bottomBand, dp(8))`).
pub const BAND_MIN_DP: f64 = 8.0;
/// The travel over which the card grows in (`reach`), dp.
pub const REACH_DP: f64 = 48.0;
/// The exit sideways for Previous and Next, dp.
pub const EXIT_SIDEWAYS_DP: f64 = 96.0;
/// The exit down for nothing, dp.
pub const EXIT_DOWN_DP: f64 = 64.0;
/// The room the shell's window kept above the card (`cardRoom`: `overviewDistance × 0.6 + dp(120)`), dp.
pub const ROOM_DP: f64 = 120.0;

/// The exit's x direction: Previous 1 (to the right), Next −1, else 0.
pub fn exit_x(target: NavigationOutcome) -> f64 {
    match target {
        NavigationOutcome::Previous => 1.0,
        NavigationOutcome::Next => -1.0,
        _ => 0.0,
    }
}

/// The exit's y direction: nothing 1 (down), else 0.
pub fn exit_y(target: NavigationOutcome) -> f64 {
    if target == NavigationOutcome::None {
        1.0
    } else {
        0.0
    }
}

/// `cardHolder.scale`: `1.08 + exit × 0.15` for Recents, else 1.
pub fn scale_of(target: NavigationOutcome, exit: f64) -> f64 {
    if target == NavigationOutcome::Recents {
        1.08 + exit * 0.15
    } else {
        1.0
    }
}

/// `iconOf(target)`: Material Symbols names: `grid_view` (Recents), `arrow_back` (Previous), `arrow_forward` (Next),
/// `expand_less` otherwise.
pub fn icon_of(target: NavigationOutcome) -> &'static str {
    match target {
        NavigationOutcome::Recents => "grid_view",
        NavigationOutcome::Previous => "arrow_back",
        NavigationOutcome::Next => "arrow_forward",
        _ => "expand_less",
    }
}

/// `labelOf(target)`: "Recent apps", "Previous window", "Next window", "" otherwise.
pub fn label_of(target: NavigationOutcome) -> &'static str {
    match target {
        NavigationOutcome::Recents => "Recent apps",
        NavigationOutcome::Previous => "Previous window",
        NavigationOutcome::Next => "Next window",
        _ => "",
    }
}

/// The card's x: `max(margin, min(window_width − width − margin, finger_x − width/2))`.
pub fn card_x(window_width: f64, width: f64, finger_x: f64, margin: f64) -> f64 {
    margin.max((window_width - width - margin).min(finger_x - width / 2.0))
}

/// The card's y: `window_height − band − height − gap − min(up, overview_distance)·0.6`.
pub fn card_y(
    window_height: f64,
    band: f64,
    height: f64,
    gap: f64,
    up: f64,
    overview_distance: f64,
) -> f64 {
    window_height - band - height - gap - up.min(overview_distance) * 0.6
}
