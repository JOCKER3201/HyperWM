// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// The properties are declared by the `define_props!` list: each is a `RuleProp` (a pair of the var and its property mask), `name()` returns the var's `Mut` (`no_anim().borrow().value_or(x)` reads its value), `name_override(other)` merges the other var's set values (`assign`) and `name_effect()` is the effect of the property.
// `reset_props` makes one `reset_rule_prop` call per prop, in the list's order (which leaves out `tonemap`).
// The custom props hold their containers by value (never null), so `reset_props` needs no null check.
// `static_` is `Mut<StaticProps>`; the dynamic tags and the tag keeper are `Mut` members.
// `new_for(Wp)` builds the applicator from the window's weak reference (the window's constructor runs before the window is shared); `Default` is an applicator without a window (HyperWM: for code that builds the window's members before its pointer exists).

use std::collections::{HashMap, HashSet};

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, reinterpret_pointer_cast};

use super::window_rule::WindowRule;
use super::window_rule_effect_container::*;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::rule::effect::effect_container::EffectStorage;
use crate::desktop::rule::engine::rule_engine;
use crate::desktop::rule::rule::*;
use crate::desktop::rule::utils::set_utils::sets_intersect;
use crate::desktop::types::overridable_var::{AlphaValue, OverridableVar, OverridePriority};
use crate::desktop::view::view::IView;
use crate::event::event_bus::bus;
use crate::helpers::math::expression::ExpressionVec2;
use crate::helpers::misc_functions::truthy;
use crate::helpers::tag_keeper::TagKeeper;
use crate::log;
use crate::protocols::types::content_type::ContentType;

/// The idle inhibit mode.
pub type IdleInhibitMode = u8;

pub const IDLEINHIBIT_NONE: IdleInhibitMode = 0;
pub const IDLEINHIBIT_ALWAYS: IdleInhibitMode = 1;
pub const IDLEINHIBIT_FULLSCREEN: IdleInhibitMode = 2;
pub const IDLEINHIBIT_FOCUS: IdleInhibitMode = 3;

/// The static props.
#[derive(Clone, Debug, Default)]
pub struct StaticProps {
    pub monitor: String,
    /// HyperWM: the `kiosk` effect, the kiosk output the window goes to (docs/KIOSK.md section 4).
    pub kiosk: String,
    pub workspace: String,
    pub group: String,

    pub floating: Option<bool>,
    pub fullscreen: Option<bool>,
    pub maximize: Option<bool>,
    pub pseudo: Option<bool>,
    pub pin: Option<bool>,
    pub no_initial_focus: Option<bool>,
    pub center: Option<bool>,

    pub fullscreen_state_client: Option<i32>,
    pub fullscreen_state_internal: Option<i32>,
    pub content: Option<i32>,
    pub no_close_for: Option<i32>,

    pub size: Option<ExpressionVec2>,
    pub position: Option<ExpressionVec2>,
    pub scrolling_width: Option<f32>,

    pub suppress_event: Vec<String>,
}

/// The custom prop container.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomPropContainer {
    pub idx: EffectStorage,
    pub prop_mask: RuleProperty,
    pub effect: String,
}

/// The props that were dynamically registered.
/// Plugins may read this.
#[derive(Clone, Debug, Default)]
pub struct OtherProps {
    pub props: HashMap<EffectStorage, CustomPropContainer>,
}

/// A prop: an overridable var and the properties of the rules that set it.
pub struct RuleProp<T> {
    value: Mut<OverridableVar<T>>,
    mask: Mut<RuleProperty>,
}

impl<T> RuleProp<T> {
    fn new(value: OverridableVar<T>) -> Self {
        RuleProp {
            value: Mut::new(value),
            mask: Mut::new(RULE_PROP_NONE),
        }
    }
}

/// Resets the rule prop.
fn reset_rule_prop<T: crate::desktop::types::overridable_var::OverridableValue>(
    prop: &RuleProp<T>,
    props: RuleProperty,
    prio: OverridePriority,
    effects_nuked: &mut HashSet<EffectStorage>,
    effect: EffectStorage,
) {
    if prop.mask.get() & props == 0 {
        return;
    }

    if prio == OverridePriority::WindowRule {
        effects_nuked.insert(effect);
        prop.mask.set(prop.mask.get() & !props);
    }

    prop.value.borrow_mut().unset(prio);
}

/// The rule result.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct RuleResult {
    needs_relayout: bool,
    tags_changed: bool,
}

macro_rules! define_props {
    ($($(#[$doc:meta])* $name:ident, $ovr:ident, $effn:ident: $t:ty = $init:expr, $eff:expr;)*) => {
        /// The window rule applicator.
        pub struct WindowRuleApplicator {
            /// Static props.
            pub static_: Mut<StaticProps>,
            /// The other props.
            pub other_props: Mut<OtherProps>,
            $($name: RuleProp<$t>,)*
            /// The dynamic tags.
            pub dynamic_tags: Mut<Vec<(String, RuleProperty)>>,
            /// The tag keeper.
            pub tag_keeper: Mut<TagKeeper>,

            window: WindowWp,
            exec_rules: Mut<Vec<Sp<WindowRule>>>,
            props_to_recheck: Mut<RuleProperty>,
        }

        impl WindowRuleApplicator {
            /// Creates the applicator of a window.
            pub fn new(w: WindowSp) -> Self {
                WindowRuleApplicator {
                    static_: Mut::new(StaticProps::default()),
                    other_props: Mut::new(OtherProps::default()),
                    $($name: RuleProp::new($init),)*
                    dynamic_tags: Mut::new(Vec::new()),
                    tag_keeper: Mut::new(TagKeeper::default()),
                    window: w.downgrade(),
                    exec_rules: Mut::new(Vec::new()),
                    props_to_recheck: Mut::new(RULE_PROP_NONE),
                }
            }

            $(
                $(#[$doc])*
                pub fn $name(&self) -> &Mut<OverridableVar<$t>> {
                    &self.$name.value
                }

                $(#[$doc])*
                pub fn $ovr(&self, other: OverridableVar<$t>) {
                    self.$name.value.borrow_mut().assign(&other);
                }

                $(#[$doc])*
                pub fn $effn(&self) -> EffectStorage {
                    $eff
                }
            )*
        }
    };
}

define_props! {
    // dynamic props
    /// `alpha`.
    alpha, alpha_override, alpha_effect: AlphaValue = OverridableVar::with_default(AlphaValue::default()), WINDOW_RULE_EFFECT_OPACITY;
    /// The `alpha_inactive` property.
    alpha_inactive, alpha_inactive_override, alpha_inactive_effect: AlphaValue = OverridableVar::with_default(AlphaValue::default()), WINDOW_RULE_EFFECT_OPACITY;
    /// The `alpha_fullscreen` property.
    alpha_fullscreen, alpha_fullscreen_override, alpha_fullscreen_effect: AlphaValue = OverridableVar::with_default(AlphaValue::default()), WINDOW_RULE_EFFECT_OPACITY;

    /// The `allows_input` property.
    allows_input, allows_input_override, allows_input_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_ALLOWS_INPUT;
    /// `decorate`.
    decorate, decorate_override, decorate_effect: bool = OverridableVar::with_default(true), WINDOW_RULE_EFFECT_DECORATE;
    /// The `focus_on_activate` property.
    focus_on_activate, focus_on_activate_override, focus_on_activate_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_FOCUS_ON_ACTIVATE;
    /// The `keep_aspect_ratio` property.
    keep_aspect_ratio, keep_aspect_ratio_override, keep_aspect_ratio_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_KEEP_ASPECT_RATIO;
    /// The `nearest_neighbor` property.
    nearest_neighbor, nearest_neighbor_override, nearest_neighbor_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NEAREST_NEIGHBOR;
    /// The `no_anim` property.
    no_anim, no_anim_override, no_anim_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_ANIM;
    /// The `no_blur` property.
    no_blur, no_blur_override, no_blur_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_BLUR;
    /// The `no_dim` property.
    no_dim, no_dim_override, no_dim_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_DIM;
    /// The `no_focus` property.
    no_focus, no_focus_override, no_focus_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_FOCUS;
    /// The `no_max_size` property.
    no_max_size, no_max_size_override, no_max_size_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_MAX_SIZE;
    /// The `no_shadow` property.
    no_shadow, no_shadow_override, no_shadow_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_SHADOW;
    /// The `no_glow` property.
    no_glow, no_glow_override, no_glow_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_GLOW;
    /// The `no_wobble` property.
    no_wobble, no_wobble_override, no_wobble_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_WOBBLE;
    /// The `no_shortcuts_inhibit` property.
    no_shortcuts_inhibit, no_shortcuts_inhibit_override, no_shortcuts_inhibit_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_SHORTCUTS_INHIBIT;
    /// `opaque`.
    opaque, opaque_override, opaque_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_OPAQUE;
    /// The `dim_around` property.
    dim_around, dim_around_override, dim_around_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_DIM_AROUND;
    /// `RGBX`.
    rgbx, rgbx_override, rgbx_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_FORCE_RGBX;
    /// The `sync_fullscreen` property.
    sync_fullscreen, sync_fullscreen_override, sync_fullscreen_effect: bool = OverridableVar::with_default(true), WINDOW_RULE_EFFECT_SYNC_FULLSCREEN;
    /// `tearing`.
    tearing, tearing_override, tearing_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_IMMEDIATE;
    /// `xray`.
    xray, xray_override, xray_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_XRAY;
    /// The `render_unfocused` property.
    render_unfocused, render_unfocused_override, render_unfocused_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_RENDER_UNFOCUSED;
    /// The `no_follow_mouse` property.
    no_follow_mouse, no_follow_mouse_override, no_follow_mouse_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_FOLLOW_MOUSE;
    /// The `no_screen_share` property.
    no_screen_share, no_screen_share_override, no_screen_share_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_SCREEN_SHARE;
    /// The `no_vrr` property.
    no_vrr, no_vrr_override, no_vrr_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_VRR;
    /// The `no_auto_hdr` property.
    no_auto_hdr, no_auto_hdr_override, no_auto_hdr_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_AUTO_HDR;
    /// The `persistent_size` property.
    persistent_size, persistent_size_override, persistent_size_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_PERSISTENT_SIZE;
    /// The `stay_focused` property.
    stay_focused, stay_focused_override, stay_focused_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_STAY_FOCUSED;
    /// The `confine_pointer` property.
    confine_pointer, confine_pointer_override, confine_pointer_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_CONFINE_POINTER;
    /// The `no_xdg_drags` property.
    no_xdg_drags, no_xdg_drags_override, no_xdg_drags_effect: bool = OverridableVar::with_default(false), WINDOW_RULE_EFFECT_NO_XDG_DRAGS;

    /// The `idle_inhibit_mode` property.
    idle_inhibit_mode, idle_inhibit_mode_override, idle_inhibit_mode_effect: i32 = OverridableVar::with_default(0), WINDOW_RULE_EFFECT_IDLE_INHIBIT;

    /// The `border_size` property (default: `general:border_size`, at least 0).
    border_size, border_size_override, border_size_effect: Integer = OverridableVar::from_config_range("general:border_size", Some(0), None), WINDOW_RULE_EFFECT_BORDER_SIZE;
    /// `rounding` (default: `decoration:rounding`, at least 0).
    rounding, rounding_override, rounding_effect: Integer = OverridableVar::from_config_range("decoration:rounding", Some(0), None), WINDOW_RULE_EFFECT_ROUNDING;
    /// `tonemap`.
    tonemap, tonemap_override, tonemap_effect: Integer = OverridableVar::with_default(1), WINDOW_RULE_EFFECT_TONEMAP;

    /// The `rounding_power` property (default: `decoration:rounding_power`).
    rounding_power, rounding_power_override, rounding_power_effect: Float = OverridableVar::from_config("decoration:rounding_power"), WINDOW_RULE_EFFECT_ROUNDING_POWER;
    /// The `scroll_mouse` property (default: `input:scroll_factor`).
    scroll_mouse, scroll_mouse_override, scroll_mouse_effect: Float = OverridableVar::from_config("input:scroll_factor"), WINDOW_RULE_EFFECT_SCROLL_MOUSE;
    /// The `scroll_touchpad` property (default: `input:touchpad:scroll_factor`).
    scroll_touchpad, scroll_touchpad_override, scroll_touchpad_effect: Float = OverridableVar::from_config("input:touchpad:scroll_factor"), WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD;

    /// The `animation_style` property.
    animation_style, animation_style_override, animation_style_effect: String = OverridableVar::with_default(String::new()), WINDOW_RULE_EFFECT_ANIMATION;

    /// The `max_size` property.
    max_size, max_size_override, max_size_effect: Vector2D = OverridableVar::with_default(Vector2D::default()), WINDOW_RULE_EFFECT_MAX_SIZE;
    /// The `min_size` property.
    min_size, min_size_override, min_size_effect: Vector2D = OverridableVar::with_default(Vector2D::default()), WINDOW_RULE_EFFECT_MIN_SIZE;

    /// The `active_border_color` property (no default).
    active_border_color, active_border_color_override, active_border_color_effect: GradientValueData = OverridableVar::default(), WINDOW_RULE_EFFECT_BORDER_COLOR;
    /// The `inactive_border_color` property (no default).
    inactive_border_color, inactive_border_color_override, inactive_border_color_effect: GradientValueData = OverridableVar::default(), WINDOW_RULE_EFFECT_BORDER_COLOR;
}

impl Default for WindowRuleApplicator {
    fn default() -> Self {
        WindowRuleApplicator::new(Sp::null())
    }
}

impl Object for WindowRuleApplicator {}
hyperwm_utils::impl_castable!(WindowRuleApplicator);

impl WindowRuleApplicator {
    /// Resets the props whose values a window rule had set and that are gone now (with a priority).
    pub fn reset_props(
        &self,
        props: RuleProperty,
        prio: OverridePriority,
    ) -> HashSet<EffectStorage> {
        let mut effects_nuked = HashSet::new();
        let n = &mut effects_nuked;

        reset_rule_prop(&self.alpha, props, prio, n, self.alpha_effect());
        reset_rule_prop(
            &self.alpha_inactive,
            props,
            prio,
            n,
            self.alpha_inactive_effect(),
        );
        reset_rule_prop(
            &self.alpha_fullscreen,
            props,
            prio,
            n,
            self.alpha_fullscreen_effect(),
        );
        reset_rule_prop(
            &self.allows_input,
            props,
            prio,
            n,
            self.allows_input_effect(),
        );
        reset_rule_prop(&self.decorate, props, prio, n, self.decorate_effect());
        reset_rule_prop(
            &self.focus_on_activate,
            props,
            prio,
            n,
            self.focus_on_activate_effect(),
        );
        reset_rule_prop(
            &self.keep_aspect_ratio,
            props,
            prio,
            n,
            self.keep_aspect_ratio_effect(),
        );
        reset_rule_prop(
            &self.nearest_neighbor,
            props,
            prio,
            n,
            self.nearest_neighbor_effect(),
        );
        reset_rule_prop(&self.no_anim, props, prio, n, self.no_anim_effect());
        reset_rule_prop(&self.no_blur, props, prio, n, self.no_blur_effect());
        reset_rule_prop(&self.no_dim, props, prio, n, self.no_dim_effect());
        reset_rule_prop(&self.no_focus, props, prio, n, self.no_focus_effect());
        reset_rule_prop(&self.no_max_size, props, prio, n, self.no_max_size_effect());
        reset_rule_prop(&self.no_shadow, props, prio, n, self.no_shadow_effect());
        reset_rule_prop(&self.no_glow, props, prio, n, self.no_glow_effect());
        reset_rule_prop(&self.no_wobble, props, prio, n, self.no_wobble_effect());
        reset_rule_prop(
            &self.no_shortcuts_inhibit,
            props,
            prio,
            n,
            self.no_shortcuts_inhibit_effect(),
        );
        reset_rule_prop(&self.opaque, props, prio, n, self.opaque_effect());
        reset_rule_prop(&self.dim_around, props, prio, n, self.dim_around_effect());
        reset_rule_prop(&self.rgbx, props, prio, n, self.rgbx_effect());
        reset_rule_prop(
            &self.sync_fullscreen,
            props,
            prio,
            n,
            self.sync_fullscreen_effect(),
        );
        reset_rule_prop(&self.tearing, props, prio, n, self.tearing_effect());
        reset_rule_prop(&self.xray, props, prio, n, self.xray_effect());
        reset_rule_prop(
            &self.render_unfocused,
            props,
            prio,
            n,
            self.render_unfocused_effect(),
        );
        reset_rule_prop(
            &self.no_follow_mouse,
            props,
            prio,
            n,
            self.no_follow_mouse_effect(),
        );
        reset_rule_prop(
            &self.no_screen_share,
            props,
            prio,
            n,
            self.no_screen_share_effect(),
        );
        reset_rule_prop(&self.no_vrr, props, prio, n, self.no_vrr_effect());
        reset_rule_prop(&self.no_auto_hdr, props, prio, n, self.no_auto_hdr_effect());
        reset_rule_prop(
            &self.persistent_size,
            props,
            prio,
            n,
            self.persistent_size_effect(),
        );
        reset_rule_prop(
            &self.stay_focused,
            props,
            prio,
            n,
            self.stay_focused_effect(),
        );
        reset_rule_prop(
            &self.idle_inhibit_mode,
            props,
            prio,
            n,
            self.idle_inhibit_mode_effect(),
        );
        reset_rule_prop(
            &self.confine_pointer,
            props,
            prio,
            n,
            self.confine_pointer_effect(),
        );
        reset_rule_prop(
            &self.no_xdg_drags,
            props,
            prio,
            n,
            self.no_xdg_drags_effect(),
        );
        reset_rule_prop(&self.border_size, props, prio, n, self.border_size_effect());
        reset_rule_prop(&self.rounding, props, prio, n, self.rounding_effect());
        reset_rule_prop(
            &self.rounding_power,
            props,
            prio,
            n,
            self.rounding_power_effect(),
        );
        reset_rule_prop(
            &self.scroll_mouse,
            props,
            prio,
            n,
            self.scroll_mouse_effect(),
        );
        reset_rule_prop(
            &self.scroll_touchpad,
            props,
            prio,
            n,
            self.scroll_touchpad_effect(),
        );
        reset_rule_prop(
            &self.animation_style,
            props,
            prio,
            n,
            self.animation_style_effect(),
        );
        reset_rule_prop(&self.max_size, props, prio, n, self.max_size_effect());
        reset_rule_prop(&self.min_size, props, prio, n, self.min_size_effect());
        reset_rule_prop(
            &self.active_border_color,
            props,
            prio,
            n,
            self.active_border_color_effect(),
        );
        reset_rule_prop(
            &self.inactive_border_color,
            props,
            prio,
            n,
            self.inactive_border_color_effect(),
        );

        if prio == OverridePriority::WindowRule {
            let removed: Vec<(String, RuleProperty)> = {
                let mut tags = self.dynamic_tags.borrow_mut(); // leaf
                let (removed, kept): (Vec<_>, Vec<_>) =
                    tags.drain(..).partition(|el| el.1 & props != 0);
                *tags = kept;
                removed
            };
            for (tag, _) in &removed {
                self.tag_keeper.borrow_mut().remove_dynamic_tag(tag);
            }

            self.other_props
                .borrow_mut()
                .props
                .retain(|_, el| el.prop_mask & props == 0);
        }

        effects_nuked
    }

    /// Applies the dynamic rule.
    fn apply_dynamic_rule(&self, rule: &Sp<WindowRule>) -> RuleResult {
        let mut result = RuleResult::default();

        for effect_data in rule.effects() {
            let key = effect_data.key;
            let effect = &effect_data.raw;
            let value = &effect_data.value;
            let mask = rule.get_properties_mask();
            let wr = OverridePriority::WindowRule;

            match key {
                WINDOW_RULE_EFFECT_NONE => {
                    log!(
                        Err,
                        "WindowRuleApplicator::apply_dynamic_rule: BUG THIS: WINDOW_RULE_EFFECT_NONE??"
                    );
                }
                WINDOW_RULE_EFFECT_ROUNDING => {
                    self.rounding.value.borrow_mut().set(value.as_int(), wr);
                    self.rounding.mask.set(self.rounding.mask.get() | mask);
                }
                WINDOW_RULE_EFFECT_ROUNDING_POWER => {
                    self.rounding_power
                        .value
                        .borrow_mut()
                        .set(value.as_float(), wr);
                    self.rounding_power
                        .mask
                        .set(self.rounding_power.mask.get() | mask);
                }
                WINDOW_RULE_EFFECT_PERSISTENT_SIZE => {
                    self.persistent_size
                        .value
                        .borrow_mut()
                        .set(value.as_bool(), wr);
                    self.persistent_size
                        .mask
                        .set(self.persistent_size.mask.get() | mask);
                }
                WINDOW_RULE_EFFECT_ANIMATION => {
                    self.animation_style
                        .value
                        .borrow_mut()
                        .set(value.as_string().to_string(), wr);
                    self.animation_style
                        .mask
                        .set(self.animation_style.mask.get() | mask);
                }
                WINDOW_RULE_EFFECT_BORDER_COLOR => {
                    let border_color = value.as_border_color();

                    if let Some(active) = &border_color.active {
                        self.active_border_color
                            .value
                            .borrow_mut()
                            .assign(&OverridableVar::with_priority(active.clone(), wr));
                    }
                    if let Some(inactive) = &border_color.inactive {
                        self.inactive_border_color
                            .value
                            .borrow_mut()
                            .assign(&OverridableVar::with_priority(inactive.clone(), wr));
                    }

                    if rule.matches_prop_bool(RULE_PROP_FOCUS, true) {
                        if border_color.active.is_none()
                            && let Some(inactive) = &border_color.inactive
                        {
                            self.active_border_color
                                .value
                                .borrow_mut()
                                .assign(&OverridableVar::with_priority(inactive.clone(), wr));
                        } else if let Some(active) = &border_color.active {
                            self.active_border_color
                                .value
                                .borrow_mut()
                                .assign(&OverridableVar::with_priority(active.clone(), wr));
                        }
                    } else if rule.matches_prop_bool(RULE_PROP_FOCUS, false) {
                        if border_color.inactive.is_none()
                            && let Some(active) = &border_color.active
                        {
                            self.inactive_border_color
                                .value
                                .borrow_mut()
                                .assign(&OverridableVar::with_priority(active.clone(), wr));
                        } else if let Some(inactive) = &border_color.inactive {
                            self.inactive_border_color
                                .value
                                .borrow_mut()
                                .assign(&OverridableVar::with_priority(inactive.clone(), wr));
                        }
                    }

                    self.active_border_color.mask.set(mask);
                    self.inactive_border_color.mask.set(mask);
                }
                WINDOW_RULE_EFFECT_IDLE_INHIBIT => {
                    self.idle_inhibit_mode
                        .value
                        .borrow_mut()
                        .set(value.as_int() as i32, wr);
                    self.idle_inhibit_mode.mask.set(mask);
                }
                WINDOW_RULE_EFFECT_OPACITY => {
                    let opacity = value.as_opacity();
                    self.alpha
                        .value
                        .borrow_mut()
                        .assign(&OverridableVar::with_priority(opacity.alpha, wr));
                    self.alpha_inactive
                        .value
                        .borrow_mut()
                        .assign(&OverridableVar::with_priority(opacity.alpha_inactive, wr));
                    self.alpha_fullscreen
                        .value
                        .borrow_mut()
                        .assign(&OverridableVar::with_priority(opacity.alpha_fullscreen, wr));
                    self.alpha.mask.set(mask);
                    self.alpha_inactive.mask.set(mask);
                    self.alpha_fullscreen.mask.set(mask);
                }
                WINDOW_RULE_EFFECT_TAG => {
                    if !effect.starts_with('-') {
                        let mut tag = match effect.strip_prefix('+') {
                            Some(t) => t.to_string(),
                            None => effect.clone(),
                        };
                        if tag.ends_with('*') {
                            tag.pop();
                        }
                        self.dynamic_tags.push((tag, mask));
                    }
                    self.tag_keeper.borrow_mut().apply_tag(effect, true);
                    result.tags_changed = true;
                }
                WINDOW_RULE_EFFECT_MAX_SIZE => {
                    'max_size: {
                        let pclamp_tiled = ConfigValue::<Integer>::new("misc:size_limits_tiled");

                        if !self.window.valid() {
                            break 'max_size;
                        }

                        let expr = value.as_expression_vec2();
                        if expr.empty() {
                            break 'max_size;
                        }

                        let vec = self.window.pin().calculate_expression(expr);
                        let Some(vec) = vec else {
                            log!(Err, "failed to parse {} as an expression", expr);
                            break 'max_size;
                        };
                        if vec.x < 1.0 || vec.y < 1.0 {
                            log!(Err, "Invalid size for maxsize");
                            break 'max_size;
                        }

                        self.max_size
                            .value
                            .borrow_mut()
                            .assign(&OverridableVar::with_priority(vec, wr));

                        if pclamp_tiled.get() != 0 || self.window.pin().is_floating() {
                            let max = self.max_size.value.borrow().value();
                            self.window.pin().clamp_window_size(None, Some(max));
                        }
                    }
                    self.max_size.mask.set(mask);
                }
                WINDOW_RULE_EFFECT_MIN_SIZE => {
                    'min_size: {
                        let pclamp_tiled = ConfigValue::<Integer>::new("misc:size_limits_tiled");

                        if !self.window.valid() {
                            break 'min_size;
                        }

                        let expr = value.as_expression_vec2();
                        if expr.empty() {
                            break 'min_size;
                        }

                        let vec = self.window.pin().calculate_expression(expr);
                        let Some(vec) = vec else {
                            log!(Err, "failed to parse {} as an expression", expr);
                            break 'min_size;
                        };

                        if vec.x < 1.0 || vec.y < 1.0 {
                            log!(Err, "Invalid size for maxsize");
                            break 'min_size;
                        }

                        self.min_size
                            .value
                            .borrow_mut()
                            .assign(&OverridableVar::with_priority(vec, wr));
                        if pclamp_tiled.get() != 0 || self.window.pin().is_floating() {
                            let min = self.min_size.value.borrow().value();
                            self.window.pin().clamp_window_size(Some(min), None);
                        }
                    }
                    self.min_size.mask.set(mask);
                }
                WINDOW_RULE_EFFECT_BORDER_SIZE => {
                    let old_border_size = self.border_size.value.borrow().value_or_default();
                    self.border_size.value.borrow_mut().set(value.as_int(), wr);
                    self.border_size
                        .mask
                        .set(self.border_size.mask.get() | mask);
                    if old_border_size != self.border_size.value.borrow().value_or_default() {
                        result.needs_relayout = true;
                    }
                }
                WINDOW_RULE_EFFECT_ALLOWS_INPUT => {
                    self.set_bool(&self.allows_input, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_DIM_AROUND => {
                    self.set_bool(&self.dim_around, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_DECORATE => self.set_bool(&self.decorate, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_FOCUS_ON_ACTIVATE => {
                    self.set_bool(&self.focus_on_activate, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_KEEP_ASPECT_RATIO => {
                    self.set_bool(&self.keep_aspect_ratio, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NEAREST_NEIGHBOR => {
                    self.set_bool(&self.nearest_neighbor, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_ANIM => self.set_bool(&self.no_anim, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_NO_BLUR => self.set_bool(&self.no_blur, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_NO_DIM => self.set_bool(&self.no_dim, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_NO_FOCUS => self.set_bool(&self.no_focus, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_NO_FOLLOW_MOUSE => {
                    self.set_bool(&self.no_follow_mouse, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_MAX_SIZE => {
                    self.set_bool(&self.no_max_size, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_SHADOW => {
                    self.set_bool(&self.no_shadow, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_GLOW => self.set_bool(&self.no_glow, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_NO_WOBBLE => {
                    self.set_bool(&self.no_wobble, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_SHORTCUTS_INHIBIT => {
                    self.set_bool(&self.no_shortcuts_inhibit, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_OPAQUE => self.set_bool(&self.opaque, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_FORCE_RGBX => self.set_bool(&self.rgbx, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_SYNC_FULLSCREEN => {
                    self.set_bool(&self.sync_fullscreen, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_IMMEDIATE => self.set_bool(&self.tearing, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_XRAY => self.set_bool(&self.xray, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_RENDER_UNFOCUSED => {
                    self.set_bool(&self.render_unfocused, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_SCREEN_SHARE => {
                    self.set_bool(&self.no_screen_share, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_NO_VRR => self.set_bool(&self.no_vrr, value.as_bool(), mask),
                WINDOW_RULE_EFFECT_NO_AUTO_HDR => {
                    self.set_bool(&self.no_auto_hdr, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_TONEMAP => {
                    self.tonemap.value.borrow_mut().set(value.as_int(), wr);
                    // the mask is added to `no_auto_hdr`'s, not `tonemap`'s
                    self.no_auto_hdr
                        .mask
                        .set(self.no_auto_hdr.mask.get() | mask);
                }
                WINDOW_RULE_EFFECT_STAY_FOCUSED => {
                    self.set_bool(&self.stay_focused, value.as_bool(), mask)
                }
                WINDOW_RULE_EFFECT_CONFINE_POINTER => {
                    self.set_bool(&self.confine_pointer, truthy(effect), mask)
                }
                WINDOW_RULE_EFFECT_NO_XDG_DRAGS => {
                    self.set_bool(&self.no_xdg_drags, truthy(effect), mask)
                }
                WINDOW_RULE_EFFECT_SCROLL_MOUSE => {
                    self.scroll_mouse
                        .value
                        .borrow_mut()
                        .set(value.as_float(), wr);
                    self.scroll_mouse
                        .mask
                        .set(self.scroll_mouse.mask.get() | mask);
                }
                WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD => {
                    self.scroll_touchpad
                        .value
                        .borrow_mut()
                        .set(value.as_float(), wr);
                    self.scroll_touchpad
                        .mask
                        .set(self.scroll_touchpad.mask.get() | mask);
                }
                _ => {
                    if key <= WINDOW_RULE_EFFECT_LAST_STATIC {
                        log!(
                            Trace,
                            "WindowRuleApplicator::apply_dynamic_rule: Skipping effect {}, not dynamic",
                            key
                        );
                        continue;
                    }

                    // custom type, add to our vec
                    let mut other = self.other_props.borrow_mut(); // leaf
                    match other.props.get_mut(&key) {
                        None => {
                            other.props.insert(
                                key,
                                CustomPropContainer {
                                    idx: key,
                                    prop_mask: mask,
                                    effect: effect.clone(),
                                },
                            );
                        }
                        Some(e) => {
                            e.prop_mask |= mask;
                            e.effect = effect.clone();
                        }
                    }
                }
            }
        }
        result
    }

    /// Sets a bool prop with the window rule priority and adds its mask.
    fn set_bool(&self, prop: &RuleProp<bool>, value: bool, mask: RuleProperty) {
        prop.value
            .borrow_mut()
            .set(value, OverridePriority::WindowRule);
        prop.mask.set(prop.mask.get() | mask);
    }

    /// Applies the static rule.
    fn apply_static_rule(&self, rule: &Sp<WindowRule>) -> RuleResult {
        for effect_data in rule.effects() {
            let key = effect_data.key;
            let value = &effect_data.value;
            let mut s = self.static_.borrow_mut(); // leaf

            match key {
                WINDOW_RULE_EFFECT_FLOAT => {
                    s.floating = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_TILE => {
                    s.floating = Some(!value.as_bool());
                }
                WINDOW_RULE_EFFECT_FULLSCREEN => {
                    s.fullscreen = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_MAXIMIZE => {
                    s.maximize = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_FULLSCREENSTATE => {
                    let fullscreen_state = value.as_fullscreen_state();
                    s.fullscreen_state_internal = Some(fullscreen_state.internal);
                    if let Some(client) = fullscreen_state.client {
                        s.fullscreen_state_client = Some(client);
                    }
                }
                WINDOW_RULE_EFFECT_MOVE => {
                    s.center = None;
                    let expr = value.as_expression_vec2();
                    if expr.empty() {
                        s.position = None;
                    } else {
                        s.position = Some(expr.clone());
                    }
                }
                WINDOW_RULE_EFFECT_SIZE => {
                    let expr = value.as_expression_vec2();
                    if expr.empty() {
                        s.size = None;
                    } else {
                        s.size = Some(expr.clone());
                    }
                }
                WINDOW_RULE_EFFECT_CENTER => {
                    s.position = None;
                    s.center = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_PSEUDO => {
                    s.pseudo = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_MONITOR => {
                    s.monitor = value.as_string().to_string();
                }
                WINDOW_RULE_EFFECT_KIOSK => {
                    // an output selector, or `none` to keep the window off the kiosk output (kiosk::policy)
                    s.kiosk = value.as_string().to_string();
                }
                WINDOW_RULE_EFFECT_WORKSPACE => {
                    s.workspace = value.as_string().to_string();
                }
                WINDOW_RULE_EFFECT_NOINITIALFOCUS => {
                    s.no_initial_focus = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_PIN => {
                    s.pin = Some(value.as_bool());
                }
                WINDOW_RULE_EFFECT_GROUP => {
                    s.group = value.as_string().to_string();
                }
                WINDOW_RULE_EFFECT_SUPPRESSEVENT => {
                    for e in value.as_string_list() {
                        s.suppress_event.push(e.clone());
                    }
                }
                WINDOW_RULE_EFFECT_CONTENT => {
                    s.content = Some(value.as_int() as i32);
                }
                WINDOW_RULE_EFFECT_NOCLOSEFOR => {
                    s.no_close_for = Some(value.as_int() as i32);
                }
                WINDOW_RULE_EFFECT_SCROLLING_WIDTH => {
                    s.scrolling_width = Some(value.as_float());
                }
                _ => {
                    log!(
                        Trace,
                        "WindowRuleApplicator::apply_static_rule: Skipping effect {}, not static",
                        key
                    );
                }
            }
        }

        RuleResult::default()
    }

    /// Reads the static rules and reports whether some props need a recheck; unless `pre_read`, the exec rules that were applied are unregistered.
    pub fn read_static_rules(&self, pre_read: bool) -> bool {
        if !self.window.valid() {
            return false;
        }

        self.static_.set(StaticProps::default());

        self.exec_rules.clear();
        let mut tags_were_changed = false;

        for r in rule_engine().rules() {
            if r.type_() != RuleType::Window {
                continue;
            }

            let wr = reinterpret_pointer_cast::<WindowRule, _>(&r);

            if !wr.matches(&self.window.lock(), true) {
                continue;
            }

            if wr.is_exec_rule() {
                self.exec_rules.push(wr);
                continue;
            }

            self.apply_static_rule(&wr);
            let res = self.apply_dynamic_rule(&wr);
            tags_were_changed = tags_were_changed || res.tags_changed;
        }

        // set a recheck for some props people might wanna use for static rules.
        if tags_were_changed {
            self.props_to_recheck
                .set(self.props_to_recheck.get() | RULE_PROP_TAG);
        }
        if self.static_.borrow().content != Some(ContentType::None as i32) {
            self.props_to_recheck
                .set(self.props_to_recheck.get() | RULE_PROP_CONTENT);
        }

        for wr in self.exec_rules.snapshot() {
            self.apply_static_rule(&wr);
            self.apply_dynamic_rule(&wr);
            if !pre_read {
                rule_engine().unregister_rule(&hyperwm_utils::upcast!(wr, dyn IRule));
            }
        }
        self.props_to_recheck.get() != RULE_PROP_NONE
    }

    /// Rechecks the static rules.
    pub fn recheck_static_rules(&self) {
        for r in rule_engine().rules() {
            if r.type_() != RuleType::Window {
                continue;
            }

            if r.get_properties_mask() & self.props_to_recheck.get() == 0 {
                continue;
            }

            let wr = reinterpret_pointer_cast::<WindowRule, _>(&r);

            if !wr.matches(&self.window.lock(), true) {
                continue;
            }

            self.apply_static_rule(&wr);
        }

        for wr in self.exec_rules.snapshot() {
            self.apply_static_rule(&wr);
        }
    }

    /// The properties changed.
    pub fn properties_changed(&self, props: RuleProperty) {
        if !self.window.valid()
            || !IView::mapped(&*self.window.pin())
            || self.window.pin().is_hidden()
        {
            return;
        }

        let mut needs_relayout = false;
        let effects_needing_recheck = self.reset_props(props, OverridePriority::WindowRule);

        for r in rule_engine().rules() {
            if r.type_() != RuleType::Window {
                continue;
            }

            let wr = reinterpret_pointer_cast::<WindowRule, _>(&r);

            if wr.is_exec_rule() {
                continue;
            }

            if wr.get_properties_mask() & props == 0
                && !sets_intersect(&wr.effects_set(), &effects_needing_recheck)
            {
                continue;
            }

            if !wr.matches(&self.window.lock(), false) {
                continue;
            }

            let res = self.apply_dynamic_rule(&wr);
            needs_relayout = needs_relayout || res.needs_relayout;
        }

        for wr in self.exec_rules.snapshot() {
            if wr.get_properties_mask() & props == 0
                && !sets_intersect(&wr.effects_set(), &effects_needing_recheck)
            {
                continue;
            }

            let res = self.apply_dynamic_rule(&wr);
            needs_relayout = needs_relayout || res.needs_relayout;
        }

        self.window.pin().update_window_data();
        self.window.pin().presentation().update_decorations();
        self.window.pin().presentation().refresh_values();

        if needs_relayout {
            if let Some(positioner) =
                crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER.try_pin()
            {
                positioner.force_recalc_for(&self.window.lock());
            }
        }

        // for plugins
        bus().events.window.update_rules.emit(self.window.lock());
    }
}

impl WindowRuleApplicator {
    /// Creates the applicator from the window's `Wp`: the
    /// window builds its applicator in its constructor, before it is shared
    /// (the applicator keeps only a weak reference to the window).
    pub fn new_for(w: WindowWp) -> Self {
        let mut s = WindowRuleApplicator::new(Sp::null());
        s.window = w;
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_utils::memory::make_shared;

    fn rule(effects: &[(EffectStorage, &str)], matches: &[(RuleProperty, &str)]) -> Sp<WindowRule> {
        let r = make_shared(WindowRule::new(""));
        for (p, s) in matches {
            r.register_match(*p, s);
        }
        for (e, raw) in effects {
            r.add_effect(*e, raw).unwrap();
        }
        r
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let a = WindowRuleApplicator::default();
        assert!(a.decorate().borrow().value_or_default());
        assert!(a.sync_fullscreen().borrow().value_or_default());
        assert!(!a.no_anim().borrow().value_or_default());
        assert_eq!(a.idle_inhibit_mode().borrow().value_or_default(), 0);
        assert_eq!(a.tonemap().borrow().value_or_default(), 1);
        assert_eq!(a.alpha().borrow().value_or_default(), AlphaValue::default());
        assert_eq!(a.animation_style().borrow().value_or_default(), "");
        assert_eq!(
            a.max_size().borrow().value_or_default(),
            Vector2D::default()
        );
        assert!(!a.active_border_color().borrow().has_value());
        assert_eq!(a.rounding_effect(), WINDOW_RULE_EFFECT_ROUNDING);
        assert_eq!(a.tearing_effect(), WINDOW_RULE_EFFECT_IMMEDIATE);
        assert_eq!(a.rgbx_effect(), WINDOW_RULE_EFFECT_FORCE_RGBX);
        assert_eq!(a.alpha_fullscreen_effect(), WINDOW_RULE_EFFECT_OPACITY);
        // no window: nothing is read or re-evaluated
        assert!(!a.read_static_rules(false));
        a.properties_changed(RULE_PROP_ALL);
    }

    #[test]
    fn overrides_merge_into_the_prop() {
        let a = WindowRuleApplicator::default();
        a.no_anim()
            .borrow_mut()
            .set(true, OverridePriority::WindowRule);
        a.no_anim_override(OverridableVar::with_priority(
            false,
            OverridePriority::SetProp,
        ));
        assert!(!a.no_anim().borrow().value());
        a.no_anim().borrow_mut().unset(OverridePriority::SetProp);
        assert!(a.no_anim().borrow().value());
    }

    #[test]
    fn dynamic_rules_set_their_props_with_the_rule_s_mask() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[
                (WINDOW_RULE_EFFECT_NO_ANIM, "1"),
                (WINDOW_RULE_EFFECT_ROUNDING, "6"),
                (WINDOW_RULE_EFFECT_ROUNDING_POWER, "3"),
                (WINDOW_RULE_EFFECT_ANIMATION, "popin 80%"),
                (WINDOW_RULE_EFFECT_IDLE_INHIBIT, "fullscreen"),
                (WINDOW_RULE_EFFECT_SCROLL_MOUSE, "2"),
                (WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD, "0.5"),
                (WINDOW_RULE_EFFECT_IMMEDIATE, "yes"),
                (WINDOW_RULE_EFFECT_CONFINE_POINTER, "on"),
                (WINDOW_RULE_EFFECT_NO_XDG_DRAGS, "0"),
                (WINDOW_RULE_EFFECT_FLOAT, "1"),
            ],
            &[(RULE_PROP_CLASS, "kitty")],
        );
        let res = a.apply_dynamic_rule(&r);
        assert_eq!(res, RuleResult::default());
        assert!(a.no_anim().borrow().value());
        assert_eq!(
            a.no_anim().borrow().get_priority(),
            OverridePriority::WindowRule
        );
        assert_eq!(a.rounding().borrow().value(), 6);
        assert_eq!(a.rounding_power().borrow().value(), 3.0);
        assert_eq!(a.animation_style().borrow().value(), "popin 80%");
        assert_eq!(
            a.idle_inhibit_mode().borrow().value(),
            IDLEINHIBIT_FULLSCREEN as i32
        );
        assert_eq!(a.scroll_mouse().borrow().value(), 2.0);
        assert_eq!(a.scroll_touchpad().borrow().value(), 0.5);
        assert!(a.tearing().borrow().value());
        assert!(a.confine_pointer().borrow().value());
        assert!(!a.no_xdg_drags().borrow().value());
        // a static effect is no dynamic prop
        assert!(a.static_.borrow().floating.is_none());
        assert_eq!(a.no_anim.mask.get(), RULE_PROP_CLASS);

        // a reset of an unrelated property keeps everything
        assert!(
            a.reset_props(RULE_PROP_TITLE, OverridePriority::WindowRule)
                .is_empty()
        );
        assert!(a.no_anim().borrow().has_value());

        // a reset of the rule's property clears the window rule values
        let nuked = a.reset_props(RULE_PROP_CLASS, OverridePriority::WindowRule);
        for e in [
            WINDOW_RULE_EFFECT_NO_ANIM,
            WINDOW_RULE_EFFECT_ROUNDING,
            WINDOW_RULE_EFFECT_ROUNDING_POWER,
            WINDOW_RULE_EFFECT_ANIMATION,
            WINDOW_RULE_EFFECT_IDLE_INHIBIT,
            WINDOW_RULE_EFFECT_SCROLL_MOUSE,
            WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD,
            WINDOW_RULE_EFFECT_IMMEDIATE,
            WINDOW_RULE_EFFECT_CONFINE_POINTER,
            WINDOW_RULE_EFFECT_NO_XDG_DRAGS,
        ] {
            assert!(nuked.contains(&e), "{e}");
        }
        assert!(!a.no_anim().borrow().has_value());
        assert!(!a.rounding().borrow().has_value());
        assert_eq!(a.no_anim.mask.get(), RULE_PROP_NONE);
    }

    #[test]
    fn a_reset_of_another_priority_keeps_the_mask() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[(WINDOW_RULE_EFFECT_NO_BLUR, "1")],
            &[(RULE_PROP_TITLE, ".*")],
        );
        a.apply_dynamic_rule(&r);
        a.no_blur()
            .borrow_mut()
            .set(false, OverridePriority::SetProp);
        let nuked = a.reset_props(RULE_PROP_TITLE, OverridePriority::SetProp);
        assert!(nuked.is_empty());
        assert!(a.no_blur().borrow().value());
        assert_eq!(a.no_blur.mask.get(), RULE_PROP_TITLE);
    }

    #[test]
    fn tonemap_sets_no_auto_hdr_s_mask_and_is_never_reset() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[(WINDOW_RULE_EFFECT_TONEMAP, "clamp")],
            &[(RULE_PROP_TITLE, "x")],
        );
        a.apply_dynamic_rule(&r);
        assert_eq!(a.tonemap().borrow().value(), 2);
        assert_eq!(a.tonemap.mask.get(), RULE_PROP_NONE);
        assert_eq!(a.no_auto_hdr.mask.get(), RULE_PROP_TITLE);
        let nuked = a.reset_props(RULE_PROP_TITLE, OverridePriority::WindowRule);
        assert_eq!(nuked, HashSet::from([WINDOW_RULE_EFFECT_NO_AUTO_HDR]));
        assert_eq!(a.tonemap().borrow().value(), 2);
    }

    #[test]
    fn border_size_changes_need_a_relayout() {
        let a = WindowRuleApplicator::default();
        a.border_size()
            .borrow_mut()
            .set(2, OverridePriority::Layout);
        let r = rule(
            &[(WINDOW_RULE_EFFECT_BORDER_SIZE, "4")],
            &[(RULE_PROP_TITLE, "x")],
        );
        assert!(a.apply_dynamic_rule(&r).needs_relayout);
        assert_eq!(a.border_size().borrow().value(), 4);
        // the same size again changes nothing
        assert!(!a.apply_dynamic_rule(&r).needs_relayout);
    }

    #[test]
    fn opacity_sets_all_three_alphas() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[(WINDOW_RULE_EFFECT_OPACITY, "0.9 override 0.5")],
            &[(RULE_PROP_TAG, "t")],
        );
        a.apply_dynamic_rule(&r);
        assert_eq!(
            a.alpha().borrow().value(),
            AlphaValue {
                alpha: 0.9,
                overridden: true
            }
        );
        assert_eq!(
            a.alpha_inactive().borrow().value(),
            AlphaValue {
                alpha: 0.5,
                overridden: false
            }
        );
        assert_eq!(a.alpha_fullscreen().borrow().value(), AlphaValue::default());
        assert_eq!(a.alpha_inactive.mask.get(), RULE_PROP_TAG);
    }

    #[test]
    fn border_colors_follow_the_focus_match() {
        let hex = |v: &OverridableVar<GradientValueData>| v.value().colors[0].get_as_hex();

        // one colour of a focused rule colours the active border too
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[(
                WINDOW_RULE_EFFECT_BORDER_COLOR,
                "rgb(ff0000) 45deg rgb(00ff00)",
            )],
            &[(RULE_PROP_FOCUS, "1")],
        );
        a.apply_dynamic_rule(&r);
        assert_eq!(hex(&a.active_border_color().borrow()), 0xffff0000);
        assert_eq!(hex(&a.inactive_border_color().borrow()), 0xff00ff00);
        assert_eq!(a.active_border_color.mask.get(), RULE_PROP_FOCUS);

        let a = WindowRuleApplicator::default();
        let r = rule(
            &[(
                WINDOW_RULE_EFFECT_BORDER_COLOR,
                "0deg rgb(00ff00) rgb(00ff00)",
            )],
            &[(RULE_PROP_FOCUS, "1")],
        );
        a.apply_dynamic_rule(&r);
        // only an inactive gradient: a focused rule uses it for the active border
        assert_eq!(hex(&a.active_border_color().borrow()), 0xff00ff00);

        let a = WindowRuleApplicator::default();
        let r = rule(
            &[(WINDOW_RULE_EFFECT_BORDER_COLOR, "rgb(0000ff)")],
            &[(RULE_PROP_FOCUS, "0")],
        );
        a.apply_dynamic_rule(&r);
        // only an active gradient: an unfocused rule uses it for the inactive border
        assert_eq!(hex(&a.inactive_border_color().borrow()), 0xff0000ff);
        assert_eq!(hex(&a.active_border_color().borrow()), 0xff0000ff);
    }

    #[test]
    fn tags_become_dynamic_tags() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[
                (WINDOW_RULE_EFFECT_TAG, "+games"),
                (WINDOW_RULE_EFFECT_TAG, "media*"),
                (WINDOW_RULE_EFFECT_TAG, "-old"),
            ],
            &[(RULE_PROP_CLASS, "steam")],
        );
        a.tag_keeper.borrow_mut().apply_tag("old", false);
        let res = a.apply_dynamic_rule(&r);
        assert!(res.tags_changed);
        assert_eq!(
            a.dynamic_tags.get(),
            [
                ("games".to_string(), RULE_PROP_CLASS),
                ("media".to_string(), RULE_PROP_CLASS)
            ]
        );
        assert!(a.tag_keeper.borrow().is_tagged("games", false));
        assert!(a.tag_keeper.borrow().is_tagged("media", false));
        assert!(!a.tag_keeper.borrow().is_tagged("games", true));
        // "-old" removes the dynamic "old*", not the static "old"
        assert!(a.tag_keeper.borrow().is_tagged("old", true));

        a.reset_props(RULE_PROP_CLASS, OverridePriority::WindowRule);
        assert!(a.dynamic_tags.get().is_empty());
        assert!(!a.tag_keeper.borrow().is_tagged("games", false));
        assert!(a.tag_keeper.borrow().is_tagged("old", true));
    }

    #[test]
    fn custom_effects_are_kept_for_plugins() {
        let a = WindowRuleApplicator::default();
        let id = window_effects().register_effect("plugin:glow".into());
        let r = rule(&[(id, "red")], &[(RULE_PROP_TITLE, "a")]);
        a.apply_dynamic_rule(&r);
        let r2 = rule(&[(id, "blue")], &[(RULE_PROP_CLASS, "b")]);
        a.apply_dynamic_rule(&r2);
        assert_eq!(
            a.other_props.borrow().props[&id],
            CustomPropContainer {
                idx: id,
                prop_mask: RULE_PROP_TITLE | RULE_PROP_CLASS,
                effect: "blue".into()
            }
        );
        a.reset_props(RULE_PROP_CLASS, OverridePriority::WindowRule);
        assert!(a.other_props.borrow().props.is_empty());
    }

    #[test]
    fn size_limits_need_a_window() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[
                (WINDOW_RULE_EFFECT_MAX_SIZE, "800 600"),
                (WINDOW_RULE_EFFECT_MIN_SIZE, "100 100"),
            ],
            &[(RULE_PROP_TITLE, "a")],
        );
        a.apply_dynamic_rule(&r);
        assert!(!a.max_size().borrow().has_value());
        assert!(!a.min_size().borrow().has_value());
        // the masks are set all the same
        assert_eq!(a.max_size.mask.get(), RULE_PROP_TITLE);
        assert_eq!(a.min_size.mask.get(), RULE_PROP_TITLE);
    }

    #[test]
    fn static_rules_fill_the_static_props() {
        let a = WindowRuleApplicator::default();
        let r = rule(
            &[
                (WINDOW_RULE_EFFECT_TILE, "1"),
                (WINDOW_RULE_EFFECT_FULLSCREEN, "1"),
                (WINDOW_RULE_EFFECT_MAXIMIZE, "0"),
                (WINDOW_RULE_EFFECT_FULLSCREENSTATE, "2"),
                (WINDOW_RULE_EFFECT_SIZE, "50% 50%"),
                (WINDOW_RULE_EFFECT_MOVE, "10 10"),
                (WINDOW_RULE_EFFECT_PSEUDO, "1"),
                (WINDOW_RULE_EFFECT_MONITOR, "DP-1"),
                (WINDOW_RULE_EFFECT_KIOSK, "HDMI-A-2"),
                (WINDOW_RULE_EFFECT_WORKSPACE, "3 silent"),
                (WINDOW_RULE_EFFECT_NOINITIALFOCUS, "1"),
                (WINDOW_RULE_EFFECT_PIN, "1"),
                (WINDOW_RULE_EFFECT_GROUP, "set"),
                (WINDOW_RULE_EFFECT_SUPPRESSEVENT, "maximize fullscreen"),
                (WINDOW_RULE_EFFECT_CONTENT, "video"),
                (WINDOW_RULE_EFFECT_NOCLOSEFOR, "500"),
                (WINDOW_RULE_EFFECT_SCROLLING_WIDTH, "0.5"),
                (WINDOW_RULE_EFFECT_NO_ANIM, "1"),
            ],
            &[(RULE_PROP_TITLE, "a")],
        );
        a.apply_static_rule(&r);
        let s = a.static_.get();
        assert_eq!(s.floating, Some(false));
        assert_eq!(s.fullscreen, Some(true));
        assert_eq!(s.maximize, Some(false));
        assert_eq!(s.fullscreen_state_internal, Some(2));
        assert_eq!(s.fullscreen_state_client, None);
        assert_eq!(s.size.as_ref().unwrap().to_string(), "50% 50%");
        assert_eq!(s.position.as_ref().unwrap().to_string(), "10 10");
        assert_eq!(s.pseudo, Some(true));
        assert_eq!(s.monitor, "DP-1");
        // HyperWM: `kiosk <output>` (docs/KIOSK.md section 4)
        assert_eq!(s.kiosk, "HDMI-A-2");
        assert_eq!(s.workspace, "3 silent");
        assert_eq!(s.no_initial_focus, Some(true));
        assert_eq!(s.pin, Some(true));
        assert_eq!(s.group, "set");
        assert_eq!(s.suppress_event, ["maximize", "fullscreen"]);
        assert_eq!(s.content, Some(ContentType::Video as i32));
        assert_eq!(s.no_close_for, Some(500));
        assert_eq!(s.scrolling_width, Some(0.5));
        // a dynamic effect is no static prop
        assert!(!a.no_anim().borrow().has_value());

        // center and move exclude each other, an empty size or move resets it
        let r = rule(
            &[
                (WINDOW_RULE_EFFECT_CENTER, "1"),
                (WINDOW_RULE_EFFECT_SIZE, ""),
            ],
            &[(RULE_PROP_TITLE, "a")],
        );
        a.apply_static_rule(&r);
        let s = a.static_.get();
        assert_eq!(s.center, Some(true));
        assert!(s.position.is_none());
        assert!(s.size.is_none());
        let r = rule(
            &[(WINDOW_RULE_EFFECT_MOVE, "1 2")],
            &[(RULE_PROP_TITLE, "a")],
        );
        a.apply_static_rule(&r);
        assert_eq!(a.static_.borrow().center, None);
        // suppressed events accumulate
        let r = rule(
            &[(WINDOW_RULE_EFFECT_SUPPRESSEVENT, "activate")],
            &[(RULE_PROP_TITLE, "a")],
        );
        a.apply_static_rule(&r);
        assert_eq!(
            a.static_.borrow().suppress_event,
            ["maximize", "fullscreen", "activate"]
        );
    }
}
