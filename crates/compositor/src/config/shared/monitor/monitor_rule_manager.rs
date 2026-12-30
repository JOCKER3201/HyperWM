// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `monitor_rule_mgr()` is the thread-local global slot filled on the first call.
// `all()` returns a copy and `all_mut` is a closure-based mutation, as the rules sit behind `Mut`.
// The `state_reloaded` event is emitted explicitly on every return path of `ensure_monitor_status`.
// The VRR check is the method `ensure_vrr_for_display`.

use std::cell::Cell;

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Global, Mut, Object, Wp, make_unique_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use super::monitor_rule::{AUTO_OFFSET, AutoDirs, MonitorRule, MonitorRuleComparisonResult};
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use crate::event::event_bus::bus;
use crate::log;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The events the monitor rule manager emits.
#[derive(Default)]
pub struct MonitorRuleManagerEvents {
    pub state_reloaded: SignalT<()>,
}

/// The listeners the monitor rule manager keeps.
#[derive(Default)]
struct MonitorRuleManagerListeners {
    pre_checks_render: ListenerHandle,
}

/// Holds the monitor rules and applies them to the monitors.
pub struct MonitorRuleManager {
    pub events: MonitorRuleManagerEvents,
    rules: Mut<Vec<MonitorRule>>,
    reload_scheduled: Mut<bool>,
    listeners: Mut<MonitorRuleManagerListeners>,
}

impl Object for MonitorRuleManager {}
hyperwm_utils::impl_castable!(MonitorRuleManager);

/// The fullscreen state of a workspace that `ensure_vrr` reads: whether its
/// fullscreen window has the no_vrr rule, and its content type is a game or
/// a video.
struct FullscreenInfo {
    no_vrr: bool,
    game_or_video: bool,
}

/// The fullscreen info of a workspace whose internal mode is fullscreen:
/// the fullscreen window's no_vrr rule and content type.
fn fullscreen_info(ws: &WorkspaceSp) -> Option<FullscreenInfo> {
    use crate::managers::fullscreen::fullscreen_controller::controller;
    use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
    use crate::protocols::types::content_type::ContentType;

    if controller()
        .get_fullscreen_modes_workspace(ws, true)
        .internal
        != FullscreenMode::Fullscreen
    {
        return None;
    }

    let window = controller().get_fullscreen_window_workspace(ws, true);
    // A fullscreen window hidden under the desktop or in the background asks for no VRR (docs/HOME.md section 2.2).
    if crate::home::hidden_state::window_out_of_reach(&window) {
        return None;
    }
    let content_type = window.get_content_type();
    Some(FullscreenInfo {
        no_vrr: window.rule_applicator.no_vrr().borrow().value_or_default(),
        game_or_video: content_type == ContentType::Game || content_type == ContentType::Video,
    })
}

impl MonitorRuleManager {
    pub fn new(this: &Wp<MonitorRuleManager>) -> Self {
        let s = Self {
            events: MonitorRuleManagerEvents::default(),
            rules: Mut::new(Vec::new()),
            reload_scheduled: Mut::new(false),
            listeners: Mut::new(MonitorRuleManagerListeners::default()),
        };

        let this = this.clone();
        s.listeners.borrow_mut().pre_checks_render =
            bus().events.render.pre_checks.listen(move |_m| {
                let Some(this) = this.try_pin() else {
                    return;
                };
                if this.reload_scheduled.get() {
                    this.ensure_monitor_status();
                }

                this.reload_scheduled.set(false);
            });
        s
    }

    pub fn clear(&self) {
        self.rules.clear();
    }

    pub fn add(&self, x: MonitorRule) {
        let mut x = x;
        // A kiosk output shows its own program; it mirrors nothing (docs/KIOSK.md)
        if x.kiosk {
            x.mirror_of.clear();
        }
        self.rules.erase_if(|e| e.name == x.name);
        self.rules.push(x);

        self.schedule_reload();
    }

    pub fn get(&self, pmonitor: &MonitorSp) -> MonitorRule {
        let apply_wlr_output_config = |rule: MonitorRule| -> MonitorRule {
            use crate::protocols::output_management::{
                OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC, OUTPUT_HEAD_COMMITTED_CUSTOM_MODE,
                OUTPUT_HEAD_COMMITTED_MODE, OUTPUT_HEAD_COMMITTED_POSITION,
                OUTPUT_HEAD_COMMITTED_SCALE, OUTPUT_HEAD_COMMITTED_TRANSFORM,
                PROTO_OUTPUT_MANAGEMENT,
            };

            let mut rule = rule;
            // The rule for every output no other rule names cannot make them all kiosk outputs (docs/KIOSK.md section 3)
            if rule.name.is_empty() && (rule.kiosk || !rule.kiosk_exec.is_empty()) {
                log!(
                    Warn,
                    "The monitor rule for every output cannot set kiosk or kiosk_exec, they are ignored."
                );
                rule.kiosk = false;
                rule.kiosk_exec.clear();
                rule.kiosk_over_lock = false;
            }
            // The rule manager also runs without the output management protocol (configuration tests), where no client can have set an override.
            let Some(proto) = PROTO_OUTPUT_MANAGEMENT.try_pin() else {
                return rule;
            };
            let config = proto.get_output_state_for(pmonitor.clone());
            drop(proto);

            if !config.valid() {
                return rule;
            }

            log!(
                Debug,
                "MonitorRuleManager::get_monitor_rule_for: found a wlr_output_manager override for {}",
                pmonitor.name.get()
            );

            log!(
                Debug,
                " > overriding enabled: {} -> {}",
                !rule.disabled,
                !config.enabled
            );
            rule.disabled = !config.enabled;

            if (config.committed_properties & OUTPUT_HEAD_COMMITTED_MODE) != 0
                || (config.committed_properties & OUTPUT_HEAD_COMMITTED_CUSTOM_MODE) != 0
            {
                log!(
                    Debug,
                    " > overriding mode: {:.0}x{:.0}@{:.2}Hz -> {:.0}x{:.0}@{:.2}Hz",
                    rule.resolution.x,
                    rule.resolution.y,
                    rule.refresh_rate,
                    config.resolution.x,
                    config.resolution.y,
                    config.refresh as f32 / 1000.0
                );
                rule.resolution = config.resolution;
                rule.refresh_rate = config.refresh as f32 / 1000.0;
            }

            if config.committed_properties & OUTPUT_HEAD_COMMITTED_POSITION != 0 {
                log!(
                    Debug,
                    " > overriding offset: {:.0}, {:.0} -> {:.0}, {:.0}",
                    rule.offset.x,
                    rule.offset.y,
                    config.position.x,
                    config.position.y
                );
                rule.offset = config.position;
            }

            if config.committed_properties & OUTPUT_HEAD_COMMITTED_TRANSFORM != 0 {
                log!(
                    Debug,
                    " > overriding transform: {} -> {}",
                    rule.transform.0 as u8,
                    config.transform.0 as u8
                );
                rule.transform = config.transform;
            }

            if config.committed_properties & OUTPUT_HEAD_COMMITTED_SCALE != 0 {
                log!(
                    Debug,
                    " > overriding scale: {} -> {}",
                    rule.scale as u8,
                    config.scale as u8
                );
                rule.scale = config.scale;
            }

            if config.committed_properties & OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC != 0 {
                log!(
                    Debug,
                    " > overriding vrr: {} -> {}",
                    rule.vrr.unwrap_or(0),
                    config.adaptive_sync
                );
                rule.vrr = Some(config.adaptive_sync as i32);
            }

            rule
        };

        if pmonitor.is_unsafe_fallback.get() {
            return MonitorRule {
                auto_dir: AutoDirs::Right,
                name: pmonitor.name.get(),
                resolution: Vector2D::new(1920.0, 1080.0),
                offset: AUTO_OFFSET,
                scale: 1.0,
                ..MonitorRule::default()
            };
        }

        let rules = self.rules.get();
        for r in rules.iter().rev() {
            if pmonitor.matches_static_selector(&r.name) {
                return apply_wlr_output_config(r.clone());
            }
        }

        log!(
            Warn,
            "No rule found for {}, trying to use the first.",
            pmonitor.name.get()
        );

        for r in &rules {
            if r.name.is_empty() {
                return apply_wlr_output_config(r.clone());
            }
        }

        log!(
            Warn,
            "No rules configured. Using the default hardcoded one."
        );

        let fallback_rule = MonitorRule {
            auto_dir: AutoDirs::Right,
            name: String::new(),
            resolution: Vector2D::default(),
            offset: AUTO_OFFSET,
            scale: -1.0,
            ..MonitorRule::default()
        };
        apply_wlr_output_config(fallback_rule)
    }

    pub fn all(&self) -> Vec<MonitorRule> {
        self.rules.get()
    }

    pub fn all_mut<R>(&self, f: impl FnOnce(&mut Vec<MonitorRule>) -> R) -> R {
        self.rules.with_mut(f)
    }

    pub fn schedule_reload(&self) {
        if self.reload_scheduled.get() {
            return;
        }

        self.reload_scheduled.set(true);
    }

    /// Whether a reload is scheduled (for tests and the configuration manager).
    pub fn reload_scheduled(&self) -> bool {
        self.reload_scheduled.get()
    }

    pub fn ensure_monitor_status(&self) {
        let mut mons_for_refresh: Vec<MonitorSp> = Vec::new();

        for m in monitor_state().all_monitors() {
            if !m.valid() || !m.output.valid() || m.is_unsafe_fallback.get() {
                continue;
            }

            let rule = self.get(&m);

            // An output that becomes a kiosk output (or stops being one) connects anew: its workspaces, its wl_output and its place in the layout change hands (docs/KIOSK.md section 3)
            if m.enabled.get()
                && !rule.disabled
                && rule.kiosk != m.active_monitor_rule.borrow().kiosk
            {
                log!(
                    Debug,
                    "[MonitorRuleManager] {} becomes {} output",
                    m.name.get(),
                    if rule.kiosk { "a kiosk" } else { "a desktop" }
                );
                m.on_disconnect(false);
                m.on_connect(false);
                mons_for_refresh.push(m.clone());
                continue;
            }

            let mut must_apply_soft = false;

            // check if mirror matches first of all
            if m.mirror_of.valid() == rule.mirror_of.is_empty() {
                // mismatch: we either have a mirror and rule says HEEEELLL NAW or the other way

                if m.mirror_of.valid()
                    || monitor_state()
                        .monitors()
                        .iter()
                        .any(|mm| mm.matches_static_selector(&rule.mirror_of))
                {
                    must_apply_soft = true;
                }
            }

            let active = m.active_monitor_rule.get();
            let cmp = rule.compare(&active);

            if !must_apply_soft && cmp == MonitorRuleComparisonResult::FullMatch {
                continue;
            }

            mons_for_refresh.push(m.clone());

            if cmp != MonitorRuleComparisonResult::NoMatch {
                m.apply_monitor_rule_soft(rule.clone());
                continue;
            }

            if !m.apply_monitor_rule(rule.clone()) {
                log!(
                    Err,
                    "[MonitorRuleManager] failed to apply rule to {}!",
                    m.name.get()
                );
                continue;
            }
        }

        self.reload_scheduled.set(false);

        if mons_for_refresh.is_empty() {
            self.events.state_reloaded.emit(());
            return;
        }

        for m in &mons_for_refresh {
            if !m.output.valid() {
                continue;
            }

            let disabled = m.active_monitor_rule.borrow().disabled;
            if m.enabled.get() == disabled {
                if disabled {
                    m.on_disconnect(false);
                } else {
                    m.on_connect(true);
                }
            }
        }

        for w in crate::desktop::state::window_state::window_state().windows() {
            w.update_surface_scale_transform_details(false);
        }

        crate::state::monitor_layout_controller::monitor_layout_controller().arrange();
        crate::state::monitor_layout_controller::monitor_layout_controller()
            .check_overlaps_and_notify();

        self.events.state_reloaded.emit(());
    }

    /// Ensures the VRR state of the monitor (all monitors when `None`).
    pub fn ensure_vrr(&self, pmonitor: Option<&MonitorSp>) {
        if let Some(m) = pmonitor.filter(|m| m.valid()) {
            self.ensure_vrr_for_display(m);
            return;
        }

        for m in monitor_state().monitors() {
            self.ensure_vrr_for_display(&m);
        }
    }

    fn ensure_vrr_for_display(&self, m: &MonitorSp) {
        let pvrr = ConfigValue::<Integer>::new("misc:vrr");

        if !m.output.valid() || m.created_by_user.get() {
            return;
        }

        let usevrr = match m.active_monitor_rule.borrow().vrr {
            Some(v) => v as Integer,
            None => pvrr.get(),
        };

        let output = m.output.get();
        let state = output.output_base().state.clone();

        if usevrr == 0 {
            if m.vrr_active.get() {
                state.reset_explicit_fences();
                state.set_adaptive_sync(false);

                if !m.state.commit() {
                    log!(
                        Err,
                        "Couldn't commit output {} in ensureVRR -> false",
                        output.output_base().name.get()
                    );
                }
            }
            m.vrr_active.set(false);
            return;
        }

        let pworkspace = m.active_workspace.get();

        if usevrr == 1 {
            let mut want_vrr = true;
            if pworkspace.valid() {
                if let Some(fs) = fullscreen_info(&pworkspace) {
                    want_vrr = !fs.no_vrr;
                }
            }

            if want_vrr {
                if !m.vrr_active.get() {
                    state.reset_explicit_fences();
                    state.set_adaptive_sync(true);

                    if !m.state.test() {
                        log!(
                            Debug,
                            "Pending output {} does not accept VRR.",
                            output.output_base().name.get()
                        );
                        state.set_adaptive_sync(false);
                    }

                    if !m.state.commit() {
                        log!(
                            Err,
                            "Couldn't commit output {} in ensureVRR -> true",
                            output.output_base().name.get()
                        );
                    }
                }
                m.vrr_active.set(true);
            } else {
                if m.vrr_active.get() {
                    state.reset_explicit_fences();
                    state.set_adaptive_sync(false);

                    if !m.state.commit() {
                        log!(
                            Err,
                            "Couldn't commit output {} in ensureVRR -> false",
                            output.output_base().name.get()
                        );
                    }
                }
                m.vrr_active.set(false);
            }
        } else if usevrr == 2 || usevrr == 3 {
            let fs = fullscreen_info(&pworkspace);
            let mut want_vrr = fs.is_some();
            if want_vrr && fs.as_ref().is_some_and(|f| f.no_vrr) {
                want_vrr = false;
            }

            if want_vrr && usevrr == 3 {
                want_vrr = fs.as_ref().is_some_and(|f| f.game_or_video);
            }

            if want_vrr {
                /* fullscreen */
                m.vrr_active.set(true);

                if !state.state().adaptive_sync {
                    state.set_adaptive_sync(true);

                    if !m.state.test() {
                        log!(
                            Debug,
                            "Pending output {} does not accept VRR.",
                            output.output_base().name.get()
                        );
                        state.set_adaptive_sync(false);
                    }
                }
            } else {
                m.vrr_active.set(false);

                state.set_adaptive_sync(false);
            }
        }
    }
}

global!(static MONITOR_RULE_MGR: MonitorRuleManager);

thread_local! {
    static MONITOR_RULE_MGR_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn monitor_rule_mgr() -> &'static Global<MonitorRuleManager> {
    if !MONITOR_RULE_MGR_MADE.with(|m| m.replace(true)) {
        MONITOR_RULE_MGR.set(make_unique_cyclic(MonitorRuleManager::new));
    }
    &MONITOR_RULE_MGR
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_replaces_rules_of_the_same_output_and_schedules() {
        let mgr = monitor_rule_mgr().pin();
        assert!(!mgr.reload_scheduled());
        mgr.add(MonitorRule {
            name: "DP-1".into(),
            scale: 2.0,
            ..MonitorRule::default()
        });
        mgr.add(MonitorRule {
            name: "DP-2".into(),
            ..MonitorRule::default()
        });
        mgr.add(MonitorRule {
            name: "DP-1".into(),
            scale: 1.5,
            ..MonitorRule::default()
        });
        assert!(mgr.reload_scheduled());
        let all = mgr.all();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, "DP-2");
        assert_eq!(all[1].scale, 1.5);

        // no monitors: nothing to apply, the event still fires
        let fired = std::rc::Rc::new(std::cell::Cell::new(0));
        let f = fired.clone();
        let _l = mgr
            .events
            .state_reloaded
            .listen(move |_| f.set(f.get() + 1));
        mgr.ensure_monitor_status();
        assert_eq!(fired.get(), 1);
        assert!(!mgr.reload_scheduled());
        mgr.clear();
        assert!(mgr.all().is_empty());
    }
}
