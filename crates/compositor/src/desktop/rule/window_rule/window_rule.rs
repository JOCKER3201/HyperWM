// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// `WindowRule` embeds `RuleBase` and `RuleWithEffects<WindowRuleEffect>`; `add_effect_expr` adds an effect with an expression; `matches`, `matches_prop_string` and `matches_prop_bool` match a window, or a property against a string or a bool.
// `WindowRuleEffectValue` is an enum; reading another alternative than the one it holds is an error: the `as_*` accessors panic with that message.
// The matches of a window iterate a snapshot of the registered properties and borrow each engine only for its match, after the window's value was read.

use std::collections::HashSet;

use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::string::numeric::{NumericParseResult, str_to_number};
use hyperwm_utils::string::string::trim;
use hyperwm_utils::string::var_list::VarList;
use hyperwm_utils::string::var_list2::VarList2;

use super::window_rule_applicator::{
    IDLEINHIBIT_ALWAYS, IDLEINHIBIT_FOCUS, IDLEINHIBIT_FULLSCREEN, IDLEINHIBIT_NONE,
};
use super::window_rule_effect_container::*;
use crate::config::shared::parser_utils::parser_utils::parse_color;
use crate::desktop::desktop_types::WindowSp;
use crate::desktop::rule::effect::effect_container::EffectStorage;
use crate::desktop::rule::match_engine::match_engine::IMatchEngine;
use crate::desktop::rule::rule::*;
use crate::desktop::rule::rule_with_effects::{RuleEffect, RuleWithEffects};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::types::overridable_var::AlphaValue;
use crate::desktop::view::window::window::WindowState;
use crate::helpers::color::ColorRgba;
use crate::helpers::math::expression::{ExpressionVec2, parse_expression_vec2};
use crate::helpers::misc_functions::truthy;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::protocols::types::content_type;

/// The environment variable that carries the exec rule token.
pub const EXEC_RULE_ENV_NAME: &str = "HYPERWM_EXEC_RULE_TOKEN";

/// The fullscreen state rule.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FullscreenStateRule {
    pub internal: i32,
    pub client: Option<i32>,
}

/// The opacity rule.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OpacityRule {
    pub alpha: AlphaValue,
    pub alpha_inactive: AlphaValue,
    pub alpha_fullscreen: AlphaValue,
}

/// The border color rule.
#[derive(Clone, Debug, Default)]
pub struct BorderColorRule {
    pub active: Option<GradientValueData>,
    pub inactive: Option<GradientValueData>,
}

/// The window rule effect value.
#[derive(Clone, Debug, Default)]
pub enum WindowRuleEffectValue {
    /// No value.
    #[default]
    None,
    Bool(bool),
    Int(i64),
    Float(f32),
    String(String),
    StringList(Vec<String>),
    FullscreenState(FullscreenStateRule),
    Opacity(OpacityRule),
    BorderColor(BorderColorRule),
    ExpressionVec2(ExpressionVec2),
}

impl WindowRuleEffectValue {
    /// The value as bool.
    #[track_caller]
    pub fn as_bool(&self) -> bool {
        match self {
            Self::Bool(b) => *b,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as int.
    #[track_caller]
    pub fn as_int(&self) -> i64 {
        match self {
            Self::Int(i) => *i,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as float.
    #[track_caller]
    pub fn as_float(&self) -> f32 {
        match self {
            Self::Float(f) => *f,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as string.
    #[track_caller]
    pub fn as_string(&self) -> &str {
        match self {
            Self::String(s) => s,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as string list.
    #[track_caller]
    pub fn as_string_list(&self) -> &[String] {
        match self {
            Self::StringList(l) => l,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as fullscreen state.
    #[track_caller]
    pub fn as_fullscreen_state(&self) -> &FullscreenStateRule {
        match self {
            Self::FullscreenState(f) => f,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as opacity.
    #[track_caller]
    pub fn as_opacity(&self) -> &OpacityRule {
        match self {
            Self::Opacity(o) => o,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as border color.
    #[track_caller]
    pub fn as_border_color(&self) -> &BorderColorRule {
        match self {
            Self::BorderColor(b) => b,
            _ => panic!("bad variant access"),
        }
    }

    /// The value as expression vec2.
    #[track_caller]
    pub fn as_expression_vec2(&self) -> &ExpressionVec2 {
        match self {
            Self::ExpressionVec2(e) => e,
            _ => panic!("bad variant access"),
        }
    }
}

/// The window rule effect.
#[derive(Clone, Debug)]
pub struct WindowRuleEffect {
    pub key: EffectStorage,
    pub raw: String,
    pub value: WindowRuleEffectValue,
}

impl RuleEffect for WindowRuleEffect {
    type Value = WindowRuleEffectValue;

    fn make(key: EffectStorage, raw: String, value: WindowRuleEffectValue) -> Self {
        WindowRuleEffect { key, raw, value }
    }
}

/// The numeric parse error.
fn numeric_parse_error(r: NumericParseResult) -> &'static str {
    match r {
        NumericParseResult::Bad => "bad input",
        NumericParseResult::Garbage => "garbage input",
        NumericParseResult::OutOfRange => "out of range",
        NumericParseResult::Ok => "ok",
    }
}

/// The parse int.
fn parse_int(effect_name: &str, raw: &str) -> Result<i64, String> {
    str_to_number::<i64>(raw).map_err(|e| {
        format!(
            "{} rule \"{}\" failed with: {}",
            effect_name,
            raw,
            numeric_parse_error(e)
        )
    })
}

/// The parse float.
fn parse_float(effect_name: &str, raw: &str) -> Result<f32, String> {
    str_to_number::<f32>(raw).map_err(|e| {
        format!(
            "{} rule \"{}\" failed with: {}",
            effect_name,
            raw,
            numeric_parse_error(e)
        )
    })
}

/// The parse border color token.
fn parse_border_color_token(raw: &str, token: &str) -> Result<ColorRgba, String> {
    let parsed = parse_color(token)
        .map_err(|e| format!(r#"border_color rule "{raw}" has invalid color "{token}": {e}"#))?;

    Ok(ColorRgba::from_hex(parsed as u64))
}

/// The parse fullscreen state.
fn parse_fullscreen_state(raw: &str) -> Result<FullscreenStateRule, String> {
    let vars = VarList2::new_str(raw, 0, 's', false, true);

    let mut result = FullscreenStateRule::default();

    let internal = str_to_number::<i32>(vars.get(0)).map_err(|e| {
        format!(
            "fullscreen_state rule \"{}\" failed with: {}",
            raw,
            numeric_parse_error(e)
        )
    })?;

    result.internal = internal;

    if !vars.get(1).is_empty() {
        let client = str_to_number::<i32>(vars.get(1)).map_err(|e| {
            format!(
                "fullscreen_state rule \"{}\" failed with: {}",
                raw,
                numeric_parse_error(e)
            )
        })?;

        result.client = Some(client);
    }

    Ok(result)
}

/// The parse idle inhibit mode.
fn parse_idle_inhibit_mode(raw: &str) -> Result<i64, String> {
    match raw {
        "none" => Ok(IDLEINHIBIT_NONE as i64),
        "always" => Ok(IDLEINHIBIT_ALWAYS as i64),
        "focus" => Ok(IDLEINHIBIT_FOCUS as i64),
        "fullscreen" => Ok(IDLEINHIBIT_FULLSCREEN as i64),
        _ => Err(format!("idle_inhibit rule has unknown mode \"{raw}\"")),
    }
}

/// The parse opacity rule.
fn parse_opacity_rule(raw: &str) -> Result<OpacityRule, String> {
    let vars = VarList2::new_str(raw, 0, ' ', false, true);

    let mut opacity_idx = 0;
    let mut result = OpacityRule::default();

    for r in vars.iter() {
        if r == "opacity" {
            continue;
        }

        if r == "override" {
            if opacity_idx == 1 {
                result.alpha.overridden = true;
            } else if opacity_idx == 2 {
                result.alpha_inactive.overridden = true;
            } else if opacity_idx == 3 {
                result.alpha_fullscreen.overridden = true;
            }
        } else {
            let alpha = str_to_number::<f32>(r).map_err(|e| {
                format!(
                    "opacity rule \"{}\" failed with: {}",
                    raw,
                    numeric_parse_error(e)
                )
            })?;

            if opacity_idx == 0 {
                result.alpha.alpha = alpha;
            } else if opacity_idx == 1 {
                result.alpha_inactive.alpha = alpha;
            } else if opacity_idx == 2 {
                result.alpha_fullscreen.alpha = alpha;
            } else {
                // more than 3 alpha values is an error, handled below
                return Err(format!(
                    "opacity rule \"{raw}\" failed with: more than 3 alpha values"
                ));
            }

            opacity_idx += 1;
        }
    }

    if opacity_idx == 1 {
        result.alpha_inactive = result.alpha;
        result.alpha_fullscreen = result.alpha;
    }

    Ok(result)
}

/// The angle of a `<n>deg` token: the token without its last three
/// characters, parsed with `str_to_number::<i32>`.
fn parse_angle_token(raw: &str, token: &str) -> Result<f32, String> {
    // `token.len() - 3` wraps for a shorter token; the substring then
    // takes the whole token.
    let digits = token
        .len()
        .checked_sub(3)
        .and_then(|end| token.get(..end))
        .unwrap_or(token);
    let angle = str_to_number::<i32>(digits).map_err(|e| {
        format!(
            "border_color rule \"{}\" has invalid angle \"{}\": {}",
            raw,
            token,
            numeric_parse_error(e)
        )
    })?;

    Ok((angle as f64 * (std::f64::consts::PI / 180.0)) as f32)
}

/// The parse border color rule.
fn parse_border_color_rule(raw: &str) -> Result<BorderColorRule, String> {
    let mut active_border_gradient = GradientValueData::default();
    let mut inactive_border_gradient = GradientValueData::default();
    let mut active = true;
    let colors_and_angles = VarList::new(trim(raw), 0, 's', true);

    if colors_and_angles.size() == 2 && !colors_and_angles.get(1).contains("deg") {
        let active_color = parse_border_color_token(raw, &colors_and_angles.get(0))?;

        let inactive_color = parse_border_color_token(raw, &colors_and_angles.get(1))?;

        return Ok(BorderColorRule {
            active: Some(GradientValueData::from_color(active_color)),
            inactive: Some(GradientValueData::from_color(inactive_color)),
        });
    }

    for token in colors_and_angles.iter() {
        if active && token.contains("deg") {
            active_border_gradient.angle = parse_angle_token(raw, token)?;
            active = false;
        } else if token.contains("deg") {
            inactive_border_gradient.angle = parse_angle_token(raw, token)?;
        } else {
            let color = parse_border_color_token(raw, token)?;

            if active {
                active_border_gradient.colors.push(color);
            } else {
                inactive_border_gradient.colors.push(color);
            }
        }
    }

    active_border_gradient.update_colors_ok();
    inactive_border_gradient.update_colors_ok();

    if active_border_gradient.colors.len() > 10 || inactive_border_gradient.colors.len() > 10 {
        return Err(format!(
            "border_color rule \"{raw}\" has more than 10 colors in one gradient"
        ));
    }
    if active_border_gradient.colors.is_empty() && inactive_border_gradient.colors.is_empty() {
        return Err(format!("border_color rule \"{raw}\" has no colors"));
    }

    let mut result = BorderColorRule::default();
    if !active_border_gradient.colors.is_empty() {
        result.active = Some(active_border_gradient);
    }
    if !inactive_border_gradient.colors.is_empty() {
        result.inactive = Some(inactive_border_gradient);
    }

    Ok(result)
}

/// The parse string list.
fn parse_string_list(raw: &str) -> Vec<String> {
    let mut result = Vec::new();
    let varlist = VarList2::new_str(raw, 0, 's', false, true);

    for e in varlist.iter() {
        result.push(e.to_string());
    }

    result
}

/// The parse window rule effect.
fn parse_window_rule_effect(e: EffectStorage, raw: &str) -> Result<WindowRuleEffectValue, String> {
    if window_effects().is_effect_dynamic(e) {
        return Ok(WindowRuleEffectValue::String(raw.to_string()));
    }

    let effect_name = window_effects().get_name(e);

    match e {
        WINDOW_RULE_EFFECT_NONE => Ok(WindowRuleEffectValue::None),

        WINDOW_RULE_EFFECT_FLOAT
        | WINDOW_RULE_EFFECT_TILE
        | WINDOW_RULE_EFFECT_FULLSCREEN
        | WINDOW_RULE_EFFECT_MAXIMIZE
        | WINDOW_RULE_EFFECT_CENTER
        | WINDOW_RULE_EFFECT_PSEUDO
        | WINDOW_RULE_EFFECT_NOINITIALFOCUS
        | WINDOW_RULE_EFFECT_PIN
        | WINDOW_RULE_EFFECT_PERSISTENT_SIZE
        | WINDOW_RULE_EFFECT_ALLOWS_INPUT
        | WINDOW_RULE_EFFECT_DIM_AROUND
        | WINDOW_RULE_EFFECT_DECORATE
        | WINDOW_RULE_EFFECT_FOCUS_ON_ACTIVATE
        | WINDOW_RULE_EFFECT_KEEP_ASPECT_RATIO
        | WINDOW_RULE_EFFECT_NEAREST_NEIGHBOR
        | WINDOW_RULE_EFFECT_NO_ANIM
        | WINDOW_RULE_EFFECT_NO_BLUR
        | WINDOW_RULE_EFFECT_NO_DIM
        | WINDOW_RULE_EFFECT_NO_FOCUS
        | WINDOW_RULE_EFFECT_NO_FOLLOW_MOUSE
        | WINDOW_RULE_EFFECT_NO_MAX_SIZE
        | WINDOW_RULE_EFFECT_NO_SHADOW
        | WINDOW_RULE_EFFECT_NO_GLOW
        | WINDOW_RULE_EFFECT_NO_WOBBLE
        | WINDOW_RULE_EFFECT_NO_SHORTCUTS_INHIBIT
        | WINDOW_RULE_EFFECT_OPAQUE
        | WINDOW_RULE_EFFECT_FORCE_RGBX
        | WINDOW_RULE_EFFECT_SYNC_FULLSCREEN
        | WINDOW_RULE_EFFECT_IMMEDIATE
        | WINDOW_RULE_EFFECT_XRAY
        | WINDOW_RULE_EFFECT_RENDER_UNFOCUSED
        | WINDOW_RULE_EFFECT_NO_SCREEN_SHARE
        | WINDOW_RULE_EFFECT_NO_VRR
        | WINDOW_RULE_EFFECT_NO_AUTO_HDR
        | WINDOW_RULE_EFFECT_CONFINE_POINTER
        | WINDOW_RULE_EFFECT_NO_XDG_DRAGS
        | WINDOW_RULE_EFFECT_STAY_FOCUSED => Ok(WindowRuleEffectValue::Bool(truthy(raw))),

        WINDOW_RULE_EFFECT_FULLSCREENSTATE => {
            let parsed = parse_fullscreen_state(raw)?;
            Ok(WindowRuleEffectValue::FullscreenState(parsed))
        }

        WINDOW_RULE_EFFECT_MOVE
        | WINDOW_RULE_EFFECT_SIZE
        | WINDOW_RULE_EFFECT_MAX_SIZE
        | WINDOW_RULE_EFFECT_MIN_SIZE => {
            let parsed = parse_expression_vec2(raw)
                .map_err(|e| format!("{effect_name} rule \"{raw}\" failed with: {e}"))?;
            Ok(WindowRuleEffectValue::ExpressionVec2(parsed))
        }

        WINDOW_RULE_EFFECT_MONITOR
        | WINDOW_RULE_EFFECT_KIOSK
        | WINDOW_RULE_EFFECT_WORKSPACE
        | WINDOW_RULE_EFFECT_GROUP
        | WINDOW_RULE_EFFECT_ANIMATION
        | WINDOW_RULE_EFFECT_TAG => Ok(WindowRuleEffectValue::String(raw.to_string())),

        WINDOW_RULE_EFFECT_SUPPRESSEVENT => {
            Ok(WindowRuleEffectValue::StringList(parse_string_list(raw)))
        }

        WINDOW_RULE_EFFECT_CONTENT => Ok(WindowRuleEffectValue::Int(
            content_type::from_string(raw) as i64,
        )),
        WINDOW_RULE_EFFECT_TONEMAP => Ok(WindowRuleEffectValue::Int(match raw {
            "1" | "on" => 1,
            "0" | "off" => 0,
            "clamp" => 2,
            "limited" => 3,
            "bt2390" => 4,
            _ => 1,
        })),

        WINDOW_RULE_EFFECT_NOCLOSEFOR | WINDOW_RULE_EFFECT_BORDER_SIZE => {
            let parsed = parse_int(&effect_name, raw)?;
            Ok(WindowRuleEffectValue::Int(parsed))
        }

        WINDOW_RULE_EFFECT_ROUNDING => {
            let parsed = parse_int(&effect_name, raw)?;
            if parsed < 0 {
                return Err(format!("{effect_name} rule \"{raw}\" must be non-negative"));
            }
            Ok(WindowRuleEffectValue::Int(parsed))
        }

        WINDOW_RULE_EFFECT_SCROLLING_WIDTH => {
            let parsed = parse_float(&effect_name, raw)?;
            Ok(WindowRuleEffectValue::Float(parsed))
        }

        WINDOW_RULE_EFFECT_ROUNDING_POWER => {
            let parsed = parse_float(&effect_name, raw)?;
            Ok(WindowRuleEffectValue::Float(parsed.clamp(1.0, 10.0)))
        }
        WINDOW_RULE_EFFECT_SCROLL_MOUSE | WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD => {
            let parsed = parse_float(&effect_name, raw)?;
            Ok(WindowRuleEffectValue::Float(parsed.clamp(0.01, 10.0)))
        }

        WINDOW_RULE_EFFECT_BORDER_COLOR => {
            let parsed = parse_border_color_rule(raw)?;
            Ok(WindowRuleEffectValue::BorderColor(parsed))
        }
        WINDOW_RULE_EFFECT_IDLE_INHIBIT => {
            let parsed = parse_idle_inhibit_mode(raw)?;
            Ok(WindowRuleEffectValue::Int(parsed))
        }
        WINDOW_RULE_EFFECT_OPACITY => {
            let parsed = parse_opacity_rule(raw)?;
            Ok(WindowRuleEffectValue::Opacity(parsed))
        }

        _ => Err(format!("unknown window rule effect {e}")),
    }
}

/// The window rule.
pub struct WindowRule {
    base: RuleBase,
    effects_base: RuleWithEffects<WindowRuleEffect>,
}

impl Object for WindowRule {}
hyperwm_utils::impl_castable!(WindowRule: dyn IRule);

impl IRule for WindowRule {
    fn rule_base(&self) -> &RuleBase {
        &self.base
    }

    fn type_(&self) -> RuleType {
        RuleType::Window
    }
}

impl WindowRule {
    /// Creates the rule with a name (empty by default).
    pub fn new(name: &str) -> Self {
        Self {
            base: RuleBase::new(name),
            effects_base: RuleWithEffects::new(),
        }
    }

    /// Adds an effect with its result.
    pub fn add_effect(&self, e: EffectStorage, result: &str) -> Result<(), String> {
        self.effects_base
            .add_effect(e, result, |e, r| self.parse_effect(e, r))
    }

    /// Adds an effect with an expression.
    pub fn add_effect_expr(&self, e: EffectStorage, expr: &ExpressionVec2) -> Result<(), String> {
        match e {
            WINDOW_RULE_EFFECT_MOVE
            | WINDOW_RULE_EFFECT_SIZE
            | WINDOW_RULE_EFFECT_MAX_SIZE
            | WINDOW_RULE_EFFECT_MIN_SIZE => {}
            _ => {
                return Err(format!(
                    "{} is not an expression vec2 window rule effect",
                    window_effects().get_name(e)
                ));
            }
        }

        self.effects_base.add_parsed_effect(
            e,
            WindowRuleEffectValue::ExpressionVec2(expr.clone()),
            expr.to_string(),
        )
    }

    /// The effects.
    pub fn effects(&self) -> Vec<WindowRuleEffect> {
        self.effects_base.effects()
    }

    /// The set of effects.
    pub fn effects_set(&self) -> HashSet<EffectStorage> {
        self.effects_base.effects_set()
    }

    /// The parse effect.
    fn parse_effect(
        &self,
        e: EffectStorage,
        result: &str,
    ) -> Result<WindowRuleEffectValue, String> {
        parse_window_rule_effect(e, result)
    }

    /// Whether the rule matches the window; `allow_env_lookup` allows matching the exec token in the window's process environment.
    pub fn matches(&self, w: &WindowSp, allow_env_lookup: bool) -> bool {
        if !self.can_match() {
            return false;
        }

        let props: Vec<RuleProperty> = self
            .base
            .match_engines
            .with(|m| m.keys().copied().collect());

        for prop in props {
            let engine = |f: &dyn Fn(&dyn IMatchEngine) -> bool| {
                self.base.match_engines.with(|m| f(&*m[&prop]))
            };

            match prop {
                RULE_PROP_TITLE => {
                    let v = w.metadata().title();
                    if !engine(&|e| e.match_string(&v)) {
                        return false;
                    }
                }
                RULE_PROP_INITIAL_TITLE => {
                    let v = w.metadata().initial_title();
                    if !engine(&|e| e.match_string(&v)) {
                        return false;
                    }
                }
                RULE_PROP_CLASS => {
                    let v = w.metadata().app_id();
                    if !engine(&|e| e.match_string(&v)) {
                        return false;
                    }
                }
                RULE_PROP_INITIAL_CLASS => {
                    let v = w.metadata().initial_app_id();
                    if !engine(&|e| e.match_string(&v)) {
                        return false;
                    }
                }
                RULE_PROP_FLOATING => {
                    let v = w.is_floating();
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_TAG => {
                    let keeper = w.rule_applicator.tag_keeper.get();
                    if !engine(&|e| e.match_keeper(&keeper)) {
                        return false;
                    }
                }
                RULE_PROP_XWAYLAND => {
                    let v = w.backend().is_x11();
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_FULLSCREEN => {
                    // FS states of a group are owned by the current window of the group
                    let target = group_owner(w);
                    let v = fullscreen_controller().is_fullscreen(&target);
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_PINNED => {
                    let v = (w.state.get() & WindowState::PINNED).any();
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_FOCUS => {
                    let v = focus_state().window() == *w;
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_GROUP => {
                    let v = w.grouping().group().valid();
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_MODAL => {
                    let v = w.backend().traits().modal;
                    if !engine(&|e| e.match_bool(v)) {
                        return false;
                    }
                }
                RULE_PROP_FULLSCREENSTATE_INTERNAL => {
                    // FS states of a group are owned by the current window of the group
                    let target = group_owner(w);
                    let v = fullscreen_controller()
                        .get_fullscreen_modes(&target)
                        .internal as i32;
                    if !engine(&|e| e.match_int(v)) {
                        return false;
                    }
                }
                RULE_PROP_FULLSCREENSTATE_CLIENT => {
                    // FS states of a group are owned by the current window of the group
                    let target = group_owner(w);
                    let v = fullscreen_controller().get_fullscreen_modes(&target).client as i32;
                    if !engine(&|e| e.match_int(v)) {
                        return false;
                    }
                }
                RULE_PROP_ON_WORKSPACE => {
                    let ws = w.workspace.get();
                    if !engine(&|e| e.match_workspace(&ws)) {
                        return false;
                    }
                }
                RULE_PROP_CONTENT => {
                    let ct = w.get_content_type();
                    let as_number = format!("{}", ct as usize);
                    let as_name = content_type::to_string(ct);
                    if !engine(&|e| e.match_string(&as_number))
                        && !engine(&|e| e.match_string(&as_name))
                    {
                        return false;
                    }
                }
                RULE_PROP_XDG_TAG => {
                    let tag = w.backend().metadata().tag;
                    match tag {
                        Some(tag) if engine(&|e| e.match_string(&tag)) => {}
                        _ => return false,
                    }
                }

                RULE_PROP_EXEC_TOKEN => {
                    if !allow_env_lookup {
                        continue;
                    }

                    let env = w.get_env();
                    let mut matched = false;

                    if let Some(token) = env.get(EXEC_RULE_ENV_NAME) {
                        if engine(&|e| e.match_string(token)) {
                            matched = true;
                        }
                    } else if self.has(RULE_PROP_EXEC_PID) {
                        let pid = w.backend().pid();
                        if self
                            .base
                            .match_engines
                            .with(|m| m[&RULE_PROP_EXEC_PID].match_int(pid))
                        {
                            matched = true;
                        }
                    }
                    if !matched {
                        return false;
                    }
                }

                _ => {
                    log!(Trace, "WindowRule::matches: skipping prop entry {}", prop);
                }
            }
        }

        true
    }

    /// The build from exec string.
    pub fn build_from_exec_string(s: String) -> Result<Sp<WindowRule>, String> {
        let varlist = VarList2::new(s, 0, ';', false, true);
        let wr = make_shared(WindowRule::new("__exec_rule"));

        for el in varlist.iter() {
            // split element by space, can't do better
            if let Some(space_pos) = el.find(' ') {
                // great, split and try to parse
                let lhs = &el[..space_pos];
                let effect = window_effects().get(lhs);

                let Some(effect) = effect.filter(|e| *e != WINDOW_RULE_EFFECT_NONE) else {
                    continue; // invalid...
                };

                wr.add_effect(effect, &el[space_pos + 1..])?;
                continue;
            }

            // assume 1 maybe...

            let effect = window_effects().get(el);

            let Some(effect) = effect.filter(|e| *e != WINDOW_RULE_EFFECT_NONE) else {
                continue; // invalid...
            };

            wr.add_effect(effect, "1")?;
        }

        Ok(wr)
    }

    /// Matches a property against a string.
    pub fn matches_prop_string(&self, p: RuleProperty, s: &str) -> bool {
        if !self.can_match() {
            return false;
        }

        IRule::matches_prop_string(self, p, s)
    }

    /// The matches prop bool.
    pub fn matches_prop_bool(&self, p: RuleProperty, b: bool) -> bool {
        if !self.can_match() {
            return false;
        }

        IRule::matches_prop_bool(self, p, b)
    }
}

/// The window that owns the group (the group's current window), else the window itself.
fn group_owner(w: &WindowSp) -> WindowSp {
    let group = w.grouping().group();
    if group.valid() {
        group.current()
    } else {
        w.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(e: EffectStorage, raw: &str) -> Result<WindowRuleEffectValue, String> {
        parse_window_rule_effect(e, raw)
    }

    #[test]
    fn bool_effects_are_truthy() {
        for e in [
            WINDOW_RULE_EFFECT_FLOAT,
            WINDOW_RULE_EFFECT_NO_ANIM,
            WINDOW_RULE_EFFECT_STAY_FOCUSED,
            WINDOW_RULE_EFFECT_NO_XDG_DRAGS,
            WINDOW_RULE_EFFECT_IMMEDIATE,
        ] {
            assert!(parse(e, "1").unwrap().as_bool());
            assert!(parse(e, "on").unwrap().as_bool());
            assert!(parse(e, "Yes").unwrap().as_bool());
            assert!(!parse(e, "0").unwrap().as_bool());
            assert!(!parse(e, "nope").unwrap().as_bool());
        }
        assert!(matches!(
            parse(WINDOW_RULE_EFFECT_NONE, "x").unwrap(),
            WindowRuleEffectValue::None
        ));
    }

    #[test]
    fn integer_effects_and_their_errors() {
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_BORDER_SIZE, "3").unwrap().as_int(),
            3
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_NOCLOSEFOR, "-2").unwrap().as_int(),
            -2
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_BORDER_SIZE, "x").unwrap_err(),
            "border_size rule \"x\" failed with: bad input"
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_BORDER_SIZE, "3px").unwrap_err(),
            "border_size rule \"3px\" failed with: garbage input"
        );
        assert_eq!(parse(WINDOW_RULE_EFFECT_ROUNDING, "8").unwrap().as_int(), 8);
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_ROUNDING, "-1").unwrap_err(),
            "rounding rule \"-1\" must be non-negative"
        );
    }

    #[test]
    fn float_effects_are_clamped() {
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_SCROLLING_WIDTH, "0.5")
                .unwrap()
                .as_float(),
            0.5
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_ROUNDING_POWER, "0.2")
                .unwrap()
                .as_float(),
            1.0
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_ROUNDING_POWER, "20")
                .unwrap()
                .as_float(),
            10.0
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_ROUNDING_POWER, "2.5")
                .unwrap()
                .as_float(),
            2.5
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_SCROLL_MOUSE, "0")
                .unwrap()
                .as_float(),
            0.01
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_SCROLL_TOUCHPAD, "11")
                .unwrap()
                .as_float(),
            10.0
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_SCROLL_MOUSE, "fast").unwrap_err(),
            "scroll_mouse rule \"fast\" failed with: bad input"
        );
    }

    #[test]
    fn string_effects_are_kept() {
        for e in [
            WINDOW_RULE_EFFECT_MONITOR,
            WINDOW_RULE_EFFECT_WORKSPACE,
            WINDOW_RULE_EFFECT_GROUP,
            WINDOW_RULE_EFFECT_ANIMATION,
            WINDOW_RULE_EFFECT_TAG,
        ] {
            assert_eq!(
                parse(e, "special:x silent").unwrap().as_string(),
                "special:x silent"
            );
        }
        assert_eq!(
            parse(
                WINDOW_RULE_EFFECT_SUPPRESSEVENT,
                "fullscreen  maximize\tactivate"
            )
            .unwrap()
            .as_string_list(),
            ["fullscreen", "", "maximize", "activate"]
        );
    }

    #[test]
    fn content_tonemap_and_idle_inhibit() {
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_CONTENT, "game").unwrap().as_int(),
            3
        );
        assert_eq!(parse(WINDOW_RULE_EFFECT_CONTENT, "1").unwrap().as_int(), 1);
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_CONTENT, "what").unwrap().as_int(),
            0
        );
        for (raw, v) in [
            ("1", 1),
            ("on", 1),
            ("0", 0),
            ("off", 0),
            ("clamp", 2),
            ("limited", 3),
            ("bt2390", 4),
            ("x", 1),
        ] {
            assert_eq!(
                parse(WINDOW_RULE_EFFECT_TONEMAP, raw).unwrap().as_int(),
                v,
                "{raw}"
            );
        }
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_IDLE_INHIBIT, "none")
                .unwrap()
                .as_int(),
            0
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_IDLE_INHIBIT, "always")
                .unwrap()
                .as_int(),
            1
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_IDLE_INHIBIT, "fullscreen")
                .unwrap()
                .as_int(),
            2
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_IDLE_INHIBIT, "focus")
                .unwrap()
                .as_int(),
            3
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_IDLE_INHIBIT, "sometimes").unwrap_err(),
            "idle_inhibit rule has unknown mode \"sometimes\""
        );
    }

    #[test]
    fn fullscreen_state() {
        assert_eq!(
            *parse(WINDOW_RULE_EFFECT_FULLSCREENSTATE, "2 1")
                .unwrap()
                .as_fullscreen_state(),
            FullscreenStateRule {
                internal: 2,
                client: Some(1)
            }
        );
        assert_eq!(
            *parse(WINDOW_RULE_EFFECT_FULLSCREENSTATE, "1")
                .unwrap()
                .as_fullscreen_state(),
            FullscreenStateRule {
                internal: 1,
                client: None
            }
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_FULLSCREENSTATE, "x 1").unwrap_err(),
            "fullscreen_state rule \"x 1\" failed with: bad input"
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_FULLSCREENSTATE, "1 y").unwrap_err(),
            "fullscreen_state rule \"1 y\" failed with: bad input"
        );
    }

    #[test]
    fn expression_effects() {
        let v = parse(WINDOW_RULE_EFFECT_SIZE, "640 360").unwrap();
        assert_eq!(v.as_expression_vec2().x, "640");
        assert_eq!(v.as_expression_vec2().y, "360");
        assert!(
            parse(WINDOW_RULE_EFFECT_MOVE, "")
                .unwrap()
                .as_expression_vec2()
                .empty()
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_MAX_SIZE, "800").unwrap_err(),
            "max_size rule \"800\" failed with: expression vec2 requires two expressions separated by whitespace"
        );
    }

    #[test]
    fn opacity() {
        let o = *parse(WINDOW_RULE_EFFECT_OPACITY, "0.8")
            .unwrap()
            .as_opacity();
        assert_eq!(o.alpha.alpha, 0.8);
        assert_eq!(o.alpha_inactive, o.alpha);
        assert_eq!(o.alpha_fullscreen, o.alpha);

        let o = *parse(
            WINDOW_RULE_EFFECT_OPACITY,
            "opacity 0.9 override 0.5 0.7 override",
        )
        .unwrap()
        .as_opacity();
        assert_eq!(
            o.alpha,
            AlphaValue {
                alpha: 0.9,
                overridden: true
            }
        );
        assert_eq!(
            o.alpha_inactive,
            AlphaValue {
                alpha: 0.5,
                overridden: false
            }
        );
        assert_eq!(
            o.alpha_fullscreen,
            AlphaValue {
                alpha: 0.7,
                overridden: true
            }
        );

        // an override before any value does nothing
        let o = *parse(WINDOW_RULE_EFFECT_OPACITY, "override 0.5 0.6")
            .unwrap()
            .as_opacity();
        assert!(!o.alpha.overridden);
        assert_eq!(o.alpha_fullscreen, AlphaValue::default());

        assert_eq!(
            parse(WINDOW_RULE_EFFECT_OPACITY, "0.1 0.2 0.3 0.4").unwrap_err(),
            "opacity rule \"0.1 0.2 0.3 0.4\" failed with: more than 3 alpha values"
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_OPACITY, "half").unwrap_err(),
            "opacity rule \"half\" failed with: bad input"
        );
    }

    #[test]
    fn border_colors() {
        let two = parse(WINDOW_RULE_EFFECT_BORDER_COLOR, "rgb(ff0000) rgb(00ff00)").unwrap();
        let two = two.as_border_color();
        assert_eq!(two.active.as_ref().unwrap().colors.len(), 1);
        assert_eq!(
            two.active.as_ref().unwrap().colors[0].get_as_hex(),
            0xffff0000
        );
        assert_eq!(
            two.inactive.as_ref().unwrap().colors[0].get_as_hex(),
            0xff00ff00
        );

        let gradient = parse(
            WINDOW_RULE_EFFECT_BORDER_COLOR,
            " rgba(11223344) rgb(556677) 45deg rgb(000000) 90deg ",
        )
        .unwrap();
        let gradient = gradient.as_border_color();
        let active = gradient.active.as_ref().unwrap();
        assert_eq!(active.colors.len(), 2);
        assert!((active.angle - std::f32::consts::FRAC_PI_4).abs() < 1e-6);
        assert_eq!(active.colors_ok_lab_a.len(), 8);
        let inactive = gradient.inactive.as_ref().unwrap();
        assert_eq!(inactive.colors.len(), 1);
        assert!((inactive.angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6);

        // only an angle for the active gradient: no inactive one
        let only = parse(WINDOW_RULE_EFFECT_BORDER_COLOR, "rgb(ffffff) 0deg").unwrap();
        assert!(only.as_border_color().inactive.is_none());

        assert!(
            parse(WINDOW_RULE_EFFECT_BORDER_COLOR, "not a gradient")
                .unwrap_err()
                .starts_with("border_color rule \"not a gradient\" has invalid color \"not\": ")
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_BORDER_COLOR, "90deg").unwrap_err(),
            "border_color rule \"90deg\" has no colors"
        );
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_BORDER_COLOR, "rgb(ffffff) xdeg").unwrap_err(),
            "border_color rule \"rgb(ffffff) xdeg\" has invalid angle \"xdeg\": bad input"
        );
        let eleven = ["rgb(ffffff)"; 11].join(" ");
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_BORDER_COLOR, &eleven).unwrap_err(),
            format!("border_color rule \"{eleven}\" has more than 10 colors in one gradient")
        );
    }

    #[test]
    fn dynamic_effects_are_strings_and_unknown_ones_fail() {
        let id = window_effects().register_effect("plugin:window_effect".into());
        assert_eq!(parse(id, "a b").unwrap().as_string(), "a b");
        assert_eq!(
            parse(WINDOW_RULE_EFFECT_LAST_STATIC, "1").unwrap_err(),
            format!("unknown window rule effect {WINDOW_RULE_EFFECT_LAST_STATIC}")
        );
    }

    #[test]
    fn add_effect_keeps_parsed_values() {
        let r = WindowRule::new("r");
        assert_eq!(r.name(), "r");
        assert_eq!(r.type_(), RuleType::Window);
        r.add_effect(WINDOW_RULE_EFFECT_FLOAT, "1").unwrap();
        r.add_effect(WINDOW_RULE_EFFECT_ROUNDING, "4").unwrap();
        assert!(r.add_effect(WINDOW_RULE_EFFECT_ROUNDING, "-4").is_err());
        let effects = r.effects();
        assert_eq!(effects.len(), 2);
        assert_eq!(effects[0].key, WINDOW_RULE_EFFECT_FLOAT);
        assert_eq!(effects[0].raw, "1");
        assert!(effects[0].value.as_bool());
        assert_eq!(effects[1].value.as_int(), 4);
        assert_eq!(
            r.effects_set(),
            HashSet::from([WINDOW_RULE_EFFECT_FLOAT, WINDOW_RULE_EFFECT_ROUNDING])
        );
    }

    #[test]
    fn add_effect_expr_takes_only_vector_effects() {
        let r = WindowRule::new("");
        let expr = parse_expression_vec2("monitor_w*0.5 100").unwrap();
        r.add_effect_expr(WINDOW_RULE_EFFECT_MOVE, &expr).unwrap();
        assert_eq!(r.effects()[0].raw, "monitor_w*0.5 100");
        assert_eq!(*r.effects()[0].value.as_expression_vec2(), expr);
        assert_eq!(
            r.add_effect_expr(WINDOW_RULE_EFFECT_FLOAT, &expr)
                .unwrap_err(),
            "float is not an expression vec2 window rule effect"
        );
    }

    #[test]
    fn build_from_exec_string() {
        let r = WindowRule::build_from_exec_string(
            "float; size 100 200;bogus 1;workspace 2 silent;pin".into(),
        )
        .unwrap();
        assert_eq!(r.name(), "__exec_rule");
        let effects: Vec<(EffectStorage, String)> =
            r.effects().into_iter().map(|e| (e.key, e.raw)).collect();
        // the elements are trimmed; an unknown effect is skipped
        assert_eq!(
            effects,
            [
                (WINDOW_RULE_EFFECT_FLOAT, "1".to_string()),
                (WINDOW_RULE_EFFECT_SIZE, "100 200".to_string()),
                (WINDOW_RULE_EFFECT_WORKSPACE, "2 silent".to_string()),
                (WINDOW_RULE_EFFECT_PIN, "1".to_string()),
            ]
        );
        // an effect value that does not parse fails the whole rule
        assert_eq!(
            WindowRule::build_from_exec_string("rounding -1".into())
                .err()
                .unwrap(),
            "rounding rule \"-1\" must be non-negative"
        );
        // the internal names are no effects
        let r = WindowRule::build_from_exec_string("__internal_none".into()).unwrap();
        assert!(r.effects().is_empty());
    }

    #[test]
    fn property_matches_need_an_enabled_rule_with_matches() {
        let r = WindowRule::new("");
        assert!(!r.matches_prop_bool(RULE_PROP_FOCUS, true));
        r.register_match(RULE_PROP_FOCUS, "true");
        r.register_match(RULE_PROP_TITLE, "negative:.*secret.*");
        assert!(r.matches_prop_bool(RULE_PROP_FOCUS, true));
        assert!(!r.matches_prop_bool(RULE_PROP_FOCUS, false));
        assert!(r.matches_prop_string(RULE_PROP_TITLE, "editor"));
        assert!(!r.matches_prop_string(RULE_PROP_TITLE, "my secret file"));
        r.set_enabled(false);
        assert!(!r.matches_prop_bool(RULE_PROP_FOCUS, true));
        assert!(!r.matches(&WindowSp::null(), true));
    }

    #[test]
    #[should_panic(expected = "bad variant access")]
    fn the_wrong_alternative_panics() {
        let _ = WindowRuleEffectValue::Int(1).as_bool();
    }
}
