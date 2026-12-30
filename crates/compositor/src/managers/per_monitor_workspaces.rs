// HyperWM (fleet Desktop, docs/DESKTOP.md section 4.10): workspaces per
// monitor, which HyperWM takes over from HyperDE's session script as mutter
// does in GNOME. Translated from HyperDE's `hyperde` script
// (`DESKS_PER_MONITOR`, `DESK_TEMPORARY_BASE`, `DESK_EVENTS`, `desk_block`,
// `connected_monitors`, `monitor_order`, `desk_renumbering`,
// `desk_placements`, `read_desk_order`, `update_desks`; this project's code):
// with `desktop:workspaces_per_monitor` N > 0, the monitor at index k of the
// order holds workspaces k*N+1 to (k+1)*N, its first being where it starts;
// the order is the connected monitors by position (from the left, then from
// the top), an unplugged monitor keeps its place, and workspaces are
// renumbered and moved back when the order changes.
//
// HyperDE's script wrote the order and the workspace rules into a file its
// configuration loaded before the user's, renumbered the workspaces and moved
// them, and had the configuration loaded again. HyperWM puts the rules in
// front of the configured ones in the workspace rule manager (no file is
// written), calls the workspace actions directly, and keeps the order in a
// state file (`hyperwm_utils::state`,
// `$XDG_STATE_HOME/hyperwm/workspaces-per-monitor`). HyperDE's
// `hyperde.workspace(output, desk)` for the user's rules is `workspace_for`.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::PathBuf;

use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::state::kv_state_file::KvStateFile;

use crate::config::config_value::ConfigValue;
use crate::config::shared::actions::config_actions;
use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::config::shared::workspace::workspace_rule_manager::{
    SpWorkspaceRule, workspace_rule_mgr,
};
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::state::state as workspace_state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::workspace::abstract_workspace::WorkspaceNumberedId;

/// HyperDE's `DESK_TEMPORARY_BASE`: where a workspace waits while the
/// workspaces are numbered anew, clear of every number in use (a monitor's
/// workspaces may change places with another's).
pub const DESK_TEMPORARY_BASE: u32 = 1_000_000;

/// The key of the order in the state file.
const ORDER_KEY: &str = "order";

/// A monitor with the fields that decide the order: its name, position and whether it is disabled.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeskMonitor {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub disabled: bool,
}

/// A workspace with its id and the monitor it is on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeskWorkspace {
    pub id: i64,
    pub monitor: String,
}

/// HyperDE's `desk_block`: the workspace numbers of the monitor at `index`
/// (from 0) in the order, with `per_monitor` workspaces per monitor.
pub fn desk_block(index: usize, per_monitor: u32) -> Range<i64> {
    let first = index as i64 * i64::from(per_monitor) + 1;
    first..first + i64::from(per_monitor)
}

/// HyperDE's `connected_monitors`: the names of the monitors that are on, by
/// their positions: from the left, then from the top.
pub fn connected_monitors(monitors: &[DeskMonitor]) -> Vec<String> {
    let mut usable: Vec<&DeskMonitor> = monitors
        .iter()
        .filter(|m| !m.name.is_empty() && !m.disabled)
        .collect();
    usable.sort_by(|a, b| {
        a.x.total_cmp(&b.x)
            .then(a.y.total_cmp(&b.y))
            .then(a.name.cmp(&b.name))
    });
    usable.into_iter().map(|m| m.name.clone()).collect()
}

/// HyperDE's `monitor_order`: the order of the outputs, index k holding the
/// workspaces of `desk_block(k)`: the connected monitors by their positions;
/// an output of the saved order that is not connected keeps its place, the
/// connected ones take the other places in their order and the rest come
/// after.
pub fn monitor_order(saved: &[String], monitors: &[DeskMonitor]) -> Vec<String> {
    let connected = connected_monitors(monitors);
    let mut seen = HashSet::new();
    let places: Vec<Option<String>> = saved
        .iter()
        .filter(|name| seen.insert((*name).clone()))
        .map(|name| {
            if connected.contains(name) {
                None
            } else {
                Some(name.clone())
            }
        })
        .collect();
    let mut waiting = connected.into_iter();
    let mut order: Vec<String> = Vec::new();
    for place in places {
        match place {
            Some(name) => order.push(name),
            None => {
                if let Some(next) = waiting.next() {
                    order.push(next);
                }
            }
        }
    }
    order.extend(waiting);
    order
}

/// HyperDE's `desk_renumbering`: `[(id, new id)]` for `workspaces`, the order
/// changing from `old` to `new`. A workspace of an output's old block belongs
/// to that output wherever it stands (an unplugged output's workspaces are
/// kept on another monitor): when the output moved, it goes to the same place
/// of its new block. A workspace outside every old block on an output new to
/// the order goes to that output's free numbers, lowest first. Special and
/// named workspaces, and those of an output that keeps its place, stay.
pub fn desk_renumbering(
    old: &[String],
    new: &[String],
    workspaces: &[DeskWorkspace],
    per_monitor: u32,
) -> Vec<(i64, i64)> {
    if per_monitor == 0 {
        return Vec::new();
    }
    let numbered: Vec<&DeskWorkspace> = workspaces.iter().filter(|ws| ws.id > 0).collect();
    let mut moves: Vec<(i64, i64)> = Vec::new();
    let mut strays: Vec<(i64, Range<i64>)> = Vec::new();
    for ws in &numbered {
        let index = ((ws.id - 1) / i64::from(per_monitor)) as usize;
        if index < old.len() {
            let owner = &old[index];
            if let Some(new_index) = new.iter().position(|n| n == owner) {
                let before = desk_block(index, per_monitor);
                let after = desk_block(new_index, per_monitor);
                if before != after {
                    moves.push((ws.id, after.start + (ws.id - before.start)));
                }
            }
            continue;
        }
        let output = &ws.monitor;
        if let Some(new_index) = new.iter().position(|n| n == output) {
            if !old.contains(output) && !desk_block(new_index, per_monitor).contains(&ws.id) {
                strays.push((ws.id, desk_block(new_index, per_monitor)));
            }
        }
    }
    let leaving: HashSet<i64> = moves
        .iter()
        .map(|(s, _)| *s)
        .chain(strays.iter().map(|(s, _)| *s))
        .collect();
    let mut taken: HashSet<i64> = numbered
        .iter()
        .map(|ws| ws.id)
        .filter(|id| !leaving.contains(id))
        .chain(moves.iter().map(|(_, t)| *t))
        .collect();
    for (source, block) in strays {
        if let Some(free) = block.clone().find(|n| !taken.contains(n)) {
            moves.push((source, free));
            taken.insert(free);
        }
    }
    moves
}

/// The renumbering as the calls it makes: each workspace goes
/// to a temporary number first, so that two monitors may trade their numbers.
pub fn desk_renumbering_steps(moves: &[(i64, i64)]) -> Vec<(i64, i64)> {
    let base = i64::from(DESK_TEMPORARY_BASE);
    let mut calls: Vec<(i64, i64)> = moves.iter().map(|(s, t)| (*s, base + t)).collect();
    calls.extend(moves.iter().map(|(_, t)| (base + t, *t)));
    calls
}

/// HyperDE's `desk_placements`: `[(id, output)]`: the workspaces of a
/// connected output's block that stand on another monitor (where they were
/// put while their output was away) go back to it.
pub fn desk_placements(
    order: &[String],
    monitors: &[DeskMonitor],
    workspaces: &[DeskWorkspace],
    per_monitor: u32,
) -> Vec<(i64, String)> {
    if per_monitor == 0 {
        return Vec::new();
    }
    let connected: HashSet<String> = connected_monitors(monitors).into_iter().collect();
    let mut moves = Vec::new();
    for ws in workspaces {
        if ws.id <= 0 {
            continue;
        }
        let index = ((ws.id - 1) / i64::from(per_monitor)) as usize;
        if index < order.len() && connected.contains(&order[index]) && ws.monitor != order[index] {
            moves.push((ws.id, order[index].clone()));
        }
    }
    moves
}

/// The workspace rules of the order: for each output of the
/// order, its block, the first one being where the output starts.
pub fn desk_rules(order: &[String], per_monitor: u32) -> Vec<WorkspaceRule> {
    let mut rules = Vec::new();
    for (index, name) in order.iter().enumerate() {
        let block = desk_block(index, per_monitor);
        for number in block.clone() {
            let mut rule = WorkspaceRule::default();
            rule.workspace_string = number.to_string();
            rule.monitor = name.clone();
            rule.is_default = (number == block.start).then_some(true);
            rules.push(rule);
        }
    }
    rules
}

/// The default place of the state file: `$XDG_STATE_HOME/hyperwm/...`, else
/// `$HOME/.local/state/hyperwm/...`.
fn default_state_path() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_STATE_HOME").filter(|v| !v.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(std::env::var_os("HOME")?)
            .join(".local")
            .join("state"),
    };
    Some(base.join("hyperwm").join("workspaces-per-monitor"))
}

/// The manager's listeners (HyperDE's `DESK_EVENTS`).
#[derive(Default)]
struct DeskListeners {
    monitor_added: ListenerHandle,
    monitor_removed: ListenerHandle,
    config_reloaded: ListenerHandle,
}

/// Workspaces per monitor.
pub struct PerMonitorWorkspaces {
    /// The monitors' order (output names; index k holds block k).
    order: Mut<Vec<String>>,
    /// The manager itself, for the deferred update.
    self_: Mut<Wp<PerMonitorWorkspaces>>,
    /// The rules this manager put in the workspace rule manager.
    rules: Mut<Vec<SpWorkspaceRule>>,
    /// Where the order is kept (`None`: the default place).
    state_path: Mut<Option<PathBuf>>,
    /// The open state file.
    state_file: Mut<Up<KvStateFile>>,
    /// An update waits for the event loop.
    update_scheduled: Mut<bool>,
    listeners: Mut<DeskListeners>,
}

impl Object for PerMonitorWorkspaces {
    /// The controller's rules leave the workspace rule manager with it.
    fn destructor(&self) {
        self.remove_rules();
    }
}
hyperwm_utils::impl_castable!(PerMonitorWorkspaces);

impl PerMonitorWorkspaces {
    /// The controller's members, without listeners (`create` sets them up).
    pub fn new() -> PerMonitorWorkspaces {
        PerMonitorWorkspaces {
            order: Mut::new(Vec::new()),
            self_: Mut::new(Wp::null()),
            rules: Mut::new(Vec::new()),
            state_path: Mut::new(None),
            state_file: Mut::new(Up::null()),
            update_scheduled: Mut::new(false),
            listeners: Mut::new(DeskListeners::default()),
        }
    }

    /// The controller with the order kept at the default place.
    pub fn create() -> Up<PerMonitorWorkspaces> {
        Self::create_with_state_path(None)
    }

    /// The controller with the order kept in `state_path` (`None`: the
    /// default place), following monitors and configuration reloads.
    pub fn create_with_state_path(state_path: Option<PathBuf>) -> Up<PerMonitorWorkspaces> {
        let mgr = make_unique_cyclic(|this: &Wp<PerMonitorWorkspaces>| {
            let s = PerMonitorWorkspaces {
                self_: Mut::new(this.clone()),
                state_path: Mut::new(state_path),
                ..PerMonitorWorkspaces::new()
            };
            let t = this.clone();
            s.listeners.borrow_mut().monitor_added = bus().events.monitor.added.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.schedule_update();
                }
            });
            let t = this.clone();
            s.listeners.borrow_mut().monitor_removed =
                bus().events.monitor.removed.listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.schedule_update();
                    }
                });
            let t = this.clone();
            s.listeners.borrow_mut().config_reloaded =
                bus().events.config.reloaded.listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.schedule_update();
                    }
                });
            s
        });
        mgr.update();
        mgr
    }

    /// `desktop:workspaces_per_monitor` (0 when the option is not there).
    pub fn per_monitor() -> u32 {
        let value = ConfigValue::<i64>::new("desktop:workspaces_per_monitor");
        if !value.good() {
            return 0;
        }
        u32::try_from(value.get().max(0)).unwrap_or(0)
    }

    /// The order.
    pub fn order(&self) -> Vec<String> {
        self.order.get()
    }

    /// The workspace of desk `desk` (1 to N) of an output, `None` for an
    /// output not in the order (HyperDE's `hyperde.workspace`).
    pub fn workspace_for(&self, output: &str, desk: u32) -> Option<u32> {
        let per_monitor = Self::per_monitor();
        if per_monitor == 0 {
            return None;
        }
        let index = self.order.borrow().iter().position(|n| n == output)?;
        u32::try_from(index as u64 * u64::from(per_monitor) + u64::from(desk)).ok()
    }

    /// The rules this controller keeps in the workspace rule manager.
    pub fn rules(&self) -> Vec<SpWorkspaceRule> {
        self.rules.get()
    }

    /// A monitor's coming or going brings several events and moves
    /// workspaces: the update runs once the event loop is idle (HyperDE
    /// looked half a second later).
    pub fn schedule_update(&self) {
        let Some(event_loop_manager) = G_EVENT_LOOP_MANAGER.try_pin() else {
            self.update();
            return;
        };
        if self.update_scheduled.get() {
            return;
        }
        self.update_scheduled.set(true);
        let this = self.self_.get();
        event_loop_manager.do_later(move || {
            if let Some(this) = this.try_pin() {
                this.update_scheduled.set(false);
                this.update();
            }
        });
    }

    /// The monitors that hold workspaces.
    fn desk_monitors() -> Vec<DeskMonitor> {
        monitor_state()
            .all_monitors()
            .iter()
            // HyperWM: a kiosk output holds none of the desktop's workspaces (docs/KIOSK.md section 3)
            .filter(|m| {
                m.valid()
                    && !m.is_unsafe_fallback.get()
                    && !crate::kiosk::kiosk_manager::is_kiosk_output(m)
            })
            .map(|m| {
                let position = m.position.get();
                DeskMonitor {
                    name: m.name.get(),
                    x: position.x,
                    y: position.y,
                    disabled: !m.enabled.get(),
                }
            })
            .collect()
    }

    /// The numbered workspaces.
    fn desk_workspaces() -> Vec<DeskWorkspace> {
        workspace_state()
            .workspaces_copy()
            .iter()
            .filter_map(|ws| {
                let id = ws.numbered_id()?;
                let monitor = ws.monitor.lock();
                Some(DeskWorkspace {
                    id: i64::from(id),
                    monitor: if monitor.valid() {
                        monitor.name.get()
                    } else {
                        String::new()
                    },
                })
            })
            .collect()
    }

    /// The state file, opened on first use.
    fn state_file(&self) -> Option<hyperwm_utils::memory::Pinned<KvStateFile>> {
        if !self.state_file.valid() {
            let path = self.state_path.get().or_else(default_state_path)?;
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            self.state_file.set(KvStateFile::create(path));
        }
        self.state_file.try_pin()
    }

    /// HyperDE's `read_desk_order`: the saved order; empty when there is
    /// none.
    pub fn read_order(&self) -> Vec<String> {
        let Some(file) = self.state_file() else {
            return Vec::new();
        };
        let Some(entry) = file.get(ORDER_KEY) else {
            return Vec::new();
        };
        let count = entry
            .get("count")
            .and_then(|c| c.parse::<usize>().ok())
            .unwrap_or(0);
        (0..count)
            .filter_map(|i| entry.get(&i.to_string()))
            .collect()
    }

    /// Keeps `order` in the state file.
    fn write_order(&self, order: &[String]) {
        let Some(file) = self.state_file() else {
            log!(Warn, "workspaces per monitor: no place to keep the order");
            return;
        };
        let mut data: HashMap<String, String> = order
            .iter()
            .enumerate()
            .map(|(i, name)| (i.to_string(), name.clone()))
            .collect();
        data.insert("count".to_string(), order.len().to_string());
        file.remove(ORDER_KEY);
        if !file.insert(ORDER_KEY, data) {
            log!(Warn, "workspaces per monitor: cannot keep the order");
        }
    }

    /// Takes this controller's rules out of the workspace rule manager.
    fn remove_rules(&self) {
        if self.rules.is_empty() {
            return;
        }
        let mgr = workspace_rule_mgr().pin();
        for rule in self.rules.take() {
            mgr.remove(&rule);
        }
    }

    /// Puts the rules of `order` in front of the configured ones.
    fn install_rules(&self, order: &[String], per_monitor: u32) {
        self.remove_rules();
        let mgr = workspace_rule_mgr().pin();
        let mut rules = Vec::new();
        for rule in desk_rules(order, per_monitor).into_iter().rev() {
            rules.push(mgr.add_front(rule));
        }
        rules.reverse();
        self.rules.set(rules);
    }

    /// HyperDE's `update_desks`: gives every monitor its block of workspaces
    /// by the monitors' order: numbers the workspaces of the monitors that
    /// moved anew, keeps the order and the workspace rules for it, and takes
    /// workspaces back to their monitor.
    pub fn update(&self) {
        let per_monitor = Self::per_monitor();
        if per_monitor == 0 {
            self.remove_rules();
            return;
        }

        let monitors = Self::desk_monitors();
        if connected_monitors(&monitors).is_empty() {
            return;
        }

        let saved = self.read_order();
        let order = monitor_order(&saved, &monitors);
        let moves = desk_renumbering(&saved, &order, &Self::desk_workspaces(), per_monitor);
        if !moves.is_empty() {
            for (source, target) in desk_renumbering_steps(&moves) {
                let (Ok(source), Ok(target)) = (u32::try_from(source), u32::try_from(target))
                else {
                    continue;
                };
                let ws = workspace_state()
                    .query()
                    .numbered(WorkspaceNumberedId::new(source))
                    .run();
                if !ws.valid() {
                    continue;
                }
                let _ = config_actions::change_workspace_id(ws, i64::from(target));
            }
            log!(
                Info,
                "workspaces per monitor: numbered anew for the order {}: {}",
                order.join(" "),
                moves
                    .iter()
                    .map(|(s, t)| format!("{s}->{t}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }

        if saved != order {
            self.write_order(&order);
            log!(Info, "workspaces per monitor: order {}", order.join(" "));
        }
        self.order.set(order.clone());

        // The workspace rules, and the user's rules that follow a monitor.
        self.install_rules(&order, per_monitor);

        let placements = desk_placements(&order, &monitors, &Self::desk_workspaces(), per_monitor);
        if !placements.is_empty() {
            for (number, output) in &placements {
                let Ok(number) = u32::try_from(*number) else {
                    continue;
                };
                let ws = workspace_state()
                    .query()
                    .numbered(WorkspaceNumberedId::new(number))
                    .run();
                let mon = monitor_state().query().name(output).run();
                if !ws.valid() || !mon.valid() {
                    continue;
                }
                let _ = config_actions::move_to_monitor(ws, mon);
            }
            log!(
                Info,
                "workspaces per monitor: back to their monitors: {}",
                placements
                    .iter()
                    .map(|(n, o)| format!("{n}->{o}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
    }
}

impl Default for PerMonitorWorkspaces {
    fn default() -> Self {
        PerMonitorWorkspaces::new()
    }
}

global!(
    /// Workspaces per monitor (created with the managers at startup).
    pub static G_PER_MONITOR_WORKSPACES: PerMonitorWorkspaces
);
