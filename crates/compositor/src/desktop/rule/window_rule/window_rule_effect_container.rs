// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// Written by config-manager (fleet Skeleton), because the window rule list
// resolves effect names through it; unit rules keeps it.
//
// The window rule effects are `u16` constants (the container's storage type); `window_effects()` is thread-local.

use std::cell::RefCell;

use hyperwm_utils::memory::{Sp, make_shared};

use crate::desktop::rule::effect::effect_container::{EffectContainer, EffectStorage};

pub const WINDOW_RULE_EFFECT_NONE: EffectStorage = 0;
pub const WINDOW_RULE_EFFECT_FLOAT: EffectStorage = 1;
pub const WINDOW_RULE_EFFECT_TILE: EffectStorage = 2;
pub const WINDOW_RULE_EFFECT_FULLSCREEN: EffectStorage = 3;
pub const WINDOW_RULE_EFFECT_MAXIMIZE: EffectStorage = 4;
pub const WINDOW_RULE_EFFECT_FULLSCREENSTATE: EffectStorage = 5;
pub const WINDOW_RULE_EFFECT_MOVE: EffectStorage = 6;
pub const WINDOW_RULE_EFFECT_SIZE: EffectStorage = 7;
pub const WINDOW_RULE_EFFECT_CENTER: EffectStorage = 8;
pub const WINDOW_RULE_EFFECT_PSEUDO: EffectStorage = 9;
pub const WINDOW_RULE_EFFECT_MONITOR: EffectStorage = 10;
pub const WINDOW_RULE_EFFECT_WORKSPACE: EffectStorage = 11;
pub const WINDOW_RULE_EFFECT_NOINITIALFOCUS: EffectStorage = 12;
pub const WINDOW_RULE_EFFECT_PIN: EffectStorage = 13;
pub const WINDOW_RULE_EFFECT_GROUP: EffectStorage = 14;
pub const WINDOW_RULE_EFFECT_SUPPRESSEVENT: EffectStorage = 15;
pub const WINDOW_RULE_EFFECT_CONTENT: EffectStorage = 16;
pub const WINDOW_RULE_EFFECT_NOCLOSEFOR: EffectStorage = 17;
pub const WINDOW_RULE_EFFECT_SCROLLING_WIDTH: EffectStorage = 18;
pub const WINDOW_RULE_EFFECT_ROUNDING: EffectStorage = 19;
pub const WINDOW_RULE_EFFECT_ROUNDING_POWER: EffectStorage = 20;
pub const WINDOW_RULE_EFFECT_PERSISTENT_SIZE: EffectStorage = 21;
pub const WINDOW_RULE_EFFECT_ANIMATION: EffectStorage = 22;
pub const WINDOW_RULE_EFFECT_BORDER_COLOR: EffectStorage = 23;
pub const WINDOW_RULE_EFFECT_IDLE_INHIBIT: EffectStorage = 24;
pub const WINDOW_RULE_EFFECT_OPACITY: EffectStorage = 25;
pub const WINDOW_RULE_EFFECT_TAG: EffectStorage = 26;
pub const WINDOW_RULE_EFFECT_MAX_SIZE: EffectStorage = 27;
pub const WINDOW_RULE_EFFECT_MIN_SIZE: EffectStorage = 28;
pub const WINDOW_RULE_EFFECT_BORDER_SIZE: EffectStorage = 29;
pub const WINDOW_RULE_EFFECT_ALLOWS_INPUT: EffectStorage = 30;
pub const WINDOW_RULE_EFFECT_DIM_AROUND: EffectStorage = 31;
pub const WINDOW_RULE_EFFECT_DECORATE: EffectStorage = 32;
pub const WINDOW_RULE_EFFECT_FOCUS_ON_ACTIVATE: EffectStorage = 33;
pub const WINDOW_RULE_EFFECT_KEEP_ASPECT_RATIO: EffectStorage = 34;
pub const WINDOW_RULE_EFFECT_NEAREST_NEIGHBOR: EffectStorage = 35;
pub const WINDOW_RULE_EFFECT_NO_ANIM: EffectStorage = 36;
pub const WINDOW_RULE_EFFECT_NO_BLUR: EffectStorage = 37;
pub const WINDOW_RULE_EFFECT_NO_DIM: EffectStorage = 38;
pub const WINDOW_RULE_EFFECT_NO_FOCUS: EffectStorage = 39;
pub const WINDOW_RULE_EFFECT_NO_FOLLOW_MOUSE: EffectStorage = 40;
pub const WINDOW_RULE_EFFECT_NO_MAX_SIZE: EffectStorage = 41;
pub const WINDOW_RULE_EFFECT_NO_SHADOW: EffectStorage = 42;
pub const WINDOW_RULE_EFFECT_NO_GLOW: EffectStorage = 43;
pub const WINDOW_RULE_EFFECT_NO_WOBBLE: EffectStorage = 44;
pub const WINDOW_RULE_EFFECT_NO_SHORTCUTS_INHIBIT: EffectStorage = 45;
pub const WINDOW_RULE_EFFECT_OPAQUE: EffectStorage = 46;
pub const WINDOW_RULE_EFFECT_FORCE_RGBX: EffectStorage = 47;
pub const WINDOW_RULE_EFFECT_SYNC_FULLSCREEN: EffectStorage = 48;
pub const WINDOW_RULE_EFFECT_IMMEDIATE: EffectStorage = 49;
pub const WINDOW_RULE_EFFECT_XRAY: EffectStorage = 50;
pub const WINDOW_RULE_EFFECT_RENDER_UNFOCUSED: EffectStorage = 51;
pub const WINDOW_RULE_EFFECT_NO_SCREEN_SHARE: EffectStorage = 52;
pub const WINDOW_RULE_EFFECT_NO_VRR: EffectStorage = 53;
pub const WINDOW_RULE_EFFECT_NO_AUTO_HDR: EffectStorage = 54;
pub const WINDOW_RULE_EFFECT_TONEMAP: EffectStorage = 55;
pub const WINDOW_RULE_EFFECT_SCROLL_MOUSE: EffectStorage = 56;
pub const WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD: EffectStorage = 57;
pub const WINDOW_RULE_EFFECT_STAY_FOCUSED: EffectStorage = 58;
pub const WINDOW_RULE_EFFECT_CONFINE_POINTER: EffectStorage = 59;
pub const WINDOW_RULE_EFFECT_NO_XDG_DRAGS: EffectStorage = 60;
/// HyperWM: `kiosk <output>` sends a window to a kiosk output (docs/KIOSK.md section 4).
pub const WINDOW_RULE_EFFECT_KIOSK: EffectStorage = 61;
pub const WINDOW_RULE_EFFECT_LAST_STATIC: EffectStorage = 62;

const EFFECT_STRINGS: &[&str] = &[
    "__internal_none",
    "float",
    "tile",
    "fullscreen",
    "maximize",
    "fullscreen_state",
    "move",
    "size",
    "center",
    "pseudo",
    "monitor",
    "workspace",
    "no_initial_focus",
    "pin",
    "group",
    "suppress_event",
    "content",
    "no_close_for",
    "scrolling_width",
    "rounding",
    "rounding_power",
    "persistent_size",
    "animation",
    "border_color",
    "idle_inhibit",
    "opacity",
    "tag",
    "max_size",
    "min_size",
    "border_size",
    "allows_input",
    "dim_around",
    "decorate",
    "focus_on_activate",
    "keep_aspect_ratio",
    "nearest_neighbor",
    "no_anim",
    "no_blur",
    "no_dim",
    "no_focus",
    "no_follow_mouse",
    "no_max_size",
    "no_shadow",
    "no_glow",
    "no_wobble",
    "no_shortcuts_inhibit",
    "opaque",
    "force_rgbx",
    "sync_fullscreen",
    "immediate",
    "xray",
    "render_unfocused",
    "no_screen_share",
    "no_vrr",
    "no_auto_hdr",
    "tonemap",
    "scroll_mouse",
    "scroll_touchpad",
    "stay_focused",
    "confine_pointer",
    "no_xdg_drags",
    "kiosk",
    "__internal_last_static",
];

/// The window rule effect container.
pub type WindowRuleEffectContainer = EffectContainer;

thread_local! {
    static CONTAINER: RefCell<Sp<WindowRuleEffectContainer>> = const { RefCell::new(Sp::null()) };
}

/// The window rule effects.
pub fn window_effects() -> Sp<WindowRuleEffectContainer> {
    CONTAINER.with(|c| {
        let existing = c.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let made = make_shared(EffectContainer::new(
            EFFECT_STRINGS.iter().map(|s| s.to_string()).collect(),
        ));
        *c.borrow_mut() = made.clone();
        made
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_the_enum() {
        assert_eq!(
            EFFECT_STRINGS.len() as EffectStorage,
            WINDOW_RULE_EFFECT_LAST_STATIC + 1
        );
        let c = window_effects();
        assert_eq!(c.get("no_xdg_drags"), Some(WINDOW_RULE_EFFECT_NO_XDG_DRAGS));
        assert_eq!(c.get("border_color"), Some(WINDOW_RULE_EFFECT_BORDER_COLOR));
        assert_eq!(c.get("kiosk"), Some(WINDOW_RULE_EFFECT_KIOSK));
        assert_eq!(c.get("nope"), None);
        let id = c.register_effect("plugin_effect".into());
        assert!(c.is_effect_dynamic(id));
        assert_eq!(c.get_name(id), "plugin_effect");
    }
}
