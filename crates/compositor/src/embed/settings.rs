// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM (unit embed-contract): the settings part of contract 1.6 of
// hyperwm-embed, served to the shell that runs embedded only: the shell's
// output overrides (`Host::set_output_overrides`), typed options
// (`Host::option`) and the workspace rules (`Host::workspace_rules`).
//
// The overrides are partial workspace rules per monitor id in the workspace
// rule manager (`WorkspaceRuleManager::set_output_override`), which merges the
// override of a workspace's monitor after every rule; the layouts and the
// layout code read the merged rule as before, so the override wins over the
// rules and, through them, over the options. Nothing reaches the
// configuration manager or dconf. The overrides go with the shell object
// (`registration::drop_shell_parts`) and with their output
// (`events::monitor_gone`). An override follows its output: a workspace that
// moves onto or off an overridden output takes its new merged rule's layout
// and gaps (`workspace_moved`).
//
// Options are read as the IPC request `getoption` reads them: the option's
// slot in the configuration manager (`IConfigManager::get_config_slot`,
// which holds the effective value, run-time changes included); colour
// options, which the slot stores as integers, are told apart by the
// option's value type in the table.

//! The shell's settings: output overrides, options and workspace rules
//! (contract 1.6).

use hyperwm_config::shared::complex::complex_data_type::IComplexConfigValue as _;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_config::values::types::color_value::ColorValue;
use hyperwm_embed::options::{Gaps, Gradient, OptionValue, Rgba};
use hyperwm_embed::output::OutputOverrides;
use hyperwm_embed::workspace::WorkspaceRuleInfo;
use hyperwm_embed::{HostError, OutputId};
use hyperwm_utils::memory::dynamic_pointer_cast;

use crate::config::config_manager::mgr;
use crate::config::config_value::ConfigData;
use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::WorkspaceSp;
use crate::embed::model::find_monitor;
use crate::embed::registration::G_EMBED_MANAGER;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::layout::space::space::RecalculateReason;
use crate::layout::supplementary::workspace_algo_matcher::algo_matcher;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

// --------------------------------------------------------------------- //
// Output overrides

/// `Host::set_output_overrides`.
pub fn set_output_overrides(
    output: OutputId,
    overrides: Option<OutputOverrides>,
) -> Result<(), HostError> {
    let monitor = find_monitor(output);
    if !monitor.valid() {
        return Err(HostError::NoSuchOutput(output));
    }
    if G_EMBED_MANAGER.try_pin().is_none() {
        return Err(HostError::Failed("no shell is embedded".into()));
    }
    let rule = match overrides.filter(|o| !o.is_empty()) {
        Some(overrides) => Some(override_rule(&overrides)?),
        None => None,
    };
    if workspace_rule_mgr()
        .pin()
        .set_output_override(monitor.id.get(), rule)
    {
        overrides_changed();
    }
    Ok(())
}

/// The partial workspace rule of `overrides`, after checking them.
fn override_rule(overrides: &OutputOverrides) -> Result<WorkspaceRule, HostError> {
    if let Some(layout) = &overrides.layout
        && !algo_matcher().has_tiled_algo(layout)
    {
        return Err(HostError::InvalidArgument(format!(
            "no tiled layout named {layout:?}"
        )));
    }
    for (what, gaps) in [
        ("gaps_in", overrides.gaps_in),
        ("gaps_out", overrides.gaps_out),
    ] {
        if let Some(gaps) = gaps
            && gaps.min_side() < 0
        {
            return Err(HostError::InvalidArgument(format!(
                "{what} must not be negative ({gaps:?})"
            )));
        }
    }
    let css = |g: Gaps| CssGapData {
        top: g.top,
        right: g.right,
        bottom: g.bottom,
        left: g.left,
    };
    let mut rule = WorkspaceRule::default();
    rule.layout = overrides.layout.clone();
    rule.gaps_in = overrides.gaps_in.map(css);
    rule.gaps_out = overrides.gaps_out.map(css);
    Ok(rule)
}

/// The override the shell set on `output`, if any (for tests and the
/// overview).
pub fn output_overrides(output: OutputId) -> Option<OutputOverrides> {
    let monitor = find_monitor(output);
    if !monitor.valid() {
        return None;
    }
    let rule = workspace_rule_mgr()
        .pin()
        .output_override(monitor.id.get())?;
    let gaps = |g: CssGapData| Gaps {
        top: g.top,
        right: g.right,
        bottom: g.bottom,
        left: g.left,
    };
    let mut overrides = OutputOverrides::new();
    overrides.layout = rule.layout;
    overrides.gaps_in = rule.gaps_in.map(gaps);
    overrides.gaps_out = rule.gaps_out.map(gaps);
    Some(overrides)
}

/// What goes with a shell object: every override it set.
pub(crate) fn drop_shell_overrides() {
    if !workspace_rule_mgr()
        .pin()
        .clear_output_overrides()
        .is_empty()
    {
        overrides_changed();
    }
}

/// What goes with an output: the override set on it. The output's
/// workspaces have moved to the remaining outputs when it is reported gone.
pub(crate) fn output_gone(output: OutputId) {
    if workspace_rule_mgr()
        .pin()
        .set_output_override(output.0, None)
    {
        overrides_changed();
    }
}

/// A workspace moved to another output (`workspace.move_to_monitor`, or a
/// special workspace opened on another output): the override it matches
/// follows the output it is on, so while any override is set, the workspaces
/// take the layout their merged rule names now and the moved workspace is laid
/// out again with its gaps.
pub(crate) fn workspace_moved(workspace: &WorkspaceSp) {
    if !workspace_rule_mgr().pin().has_output_overrides() || shutting_down() {
        return;
    }
    algo_matcher().update_workspace_layouts();
    if workspace.valid() {
        let space = workspace.space();
        if space.valid() {
            space.recheck_work_area();
            space.recalculate(RecalculateReason::InvalidateMonitorGeometries);
        }
    }
}

/// Whether the compositor is shutting down (nothing is laid out again then).
fn shutting_down() -> bool {
    crate::compositor::G_COMPOSITOR
        .try_pin()
        .is_some_and(|c| c.is_shutting_down.get())
}

/// The workspaces take the layout their merged rule names now, and every
/// output's workspaces are laid out again with their gaps (as a reload of the
/// workspace rules does: the layouts, then the monitors' geometries).
fn overrides_changed() {
    // At shutdown nothing is laid out again.
    if shutting_down() {
        return;
    }
    algo_matcher().update_workspace_layouts();
    let Some(layout) = G_LAYOUT_MANAGER.try_pin() else {
        return;
    };
    for monitor in monitor_state().monitors() {
        if !monitor.valid() {
            continue;
        }
        layout.invalidate_monitor_geometries(monitor.clone());
        if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
            renderer.damage_monitor(&monitor);
        }
    }
}

// --------------------------------------------------------------------- //
// Options

/// `Host::option`: the effective value of an option by its `getoption`
/// name.
pub fn option(name: &str) -> Option<OptionValue> {
    let name = name.trim();
    let manager = mgr()?;
    let slot = manager.get_config_slot(name)?;
    let value = match slot.data() {
        ConfigData::Int(v) => {
            let generic = manager.get_config_value(name).value;
            if dynamic_pointer_cast::<ColorValue, _>(&generic).valid() {
                // `0xAARRGGBB` in the integer (ColorValue).
                OptionValue::Color(Rgba::from_argb(v as u32))
            } else {
                OptionValue::Int(v)
            }
        }
        ConfigData::Float(v) => OptionValue::Float(widen(v)),
        ConfigData::Bool(v) => OptionValue::Bool(v),
        ConfigData::String(v) => OptionValue::String(v),
        ConfigData::Vec2(v) => OptionValue::Vec2(widen(v.x), widen(v.y)),
        ConfigData::CssGap(v) => OptionValue::Gaps(Gaps {
            top: v.top,
            right: v.right,
            bottom: v.bottom,
            left: v.left,
        }),
        ConfigData::Gradient(v) => {
            let mut gradient = Gradient::default();
            gradient.colors = v
                .colors
                .iter()
                .map(|c| Rgba {
                    r: c.r,
                    g: c.g,
                    b: c.b,
                    a: c.a,
                })
                .collect();
            gradient.angle = f64::from(v.angle);
            OptionValue::Gradient(gradient)
        }
        ConfigData::FontWeight(v) => OptionValue::Text(v.to_string()),
    };
    Some(value)
}

/// A single-precision value as the shortest decimal that reads back to it.
fn widen(v: f32) -> f64 {
    v.to_string().parse().unwrap_or(f64::from(v))
}

// --------------------------------------------------------------------- //
// Workspace rules

/// `Host::workspace_rules`: the rules as the IPC request `workspacerules`
/// lists them.
pub fn workspace_rules() -> Vec<WorkspaceRuleInfo> {
    workspace_rule_mgr()
        .pin()
        .get_all_workspace_rules()
        .iter()
        .map(|rule| rule_info(&rule.borrow()))
        .collect()
}

fn rule_info(rule: &WorkspaceRule) -> WorkspaceRuleInfo {
    let gaps = |g: &CssGapData| Gaps {
        top: g.top,
        right: g.right,
        bottom: g.bottom,
        left: g.left,
    };
    let mut info = WorkspaceRuleInfo::default();
    info.selector = rule.workspace_string.clone();
    info.monitor = (!rule.monitor.is_empty()).then(|| rule.monitor.clone());
    info.enabled = rule.is_enabled();
    info.default = rule.is_default;
    info.persistent = rule.is_persistent;
    info.layout = rule.layout.clone();
    info.layout_options = rule.layoutopts.clone();
    info.gaps_in = rule.gaps_in.as_ref().map(gaps);
    info.gaps_out = rule.gaps_out.as_ref().map(gaps);
    info.float_gaps = rule.float_gaps.as_ref().map(gaps);
    info.border_size = rule.border_size;
    info.border = rule.no_border.map(|v| !v);
    info.rounding = rule.no_rounding.map(|v| !v);
    info.decorate = rule.decorate;
    info.shadow = rule.no_shadow.map(|v| !v);
    info.default_name = rule.default_name.clone();
    info.on_created_empty = rule.on_created_empty_run_cmd.clone();
    info.animation_style = rule.animation_style.clone();
    info
}
