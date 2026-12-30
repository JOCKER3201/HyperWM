// HyperWM test (fleet Desktop, unit session-managers): workspaces per monitor
// (managers/per_monitor_workspaces.rs, docs/DESKTOP.md section 4.10). The
// order, renumbering and placement cases are HyperDE's `DeskTests`
// (tests/test_hyperde.py of HyperDE, this project's code) with its ten
// workspaces per monitor; the rules follow HyperDE's `desk_order_lua` (a workspace
// rule with `workspace = "1"`, the monitor and `default = true` for the first
// of each block). The order is kept in a state file under CARGO_TARGET_TMPDIR.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.

mod desktop_state_support;
mod session_support;

use std::path::PathBuf;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::per_monitor_workspaces::{
    DESK_TEMPORARY_BASE, DeskMonitor, DeskWorkspace, PerMonitorWorkspaces, connected_monitors,
    desk_block, desk_placements, desk_renumbering, desk_renumbering_steps, desk_rules,
    monitor_order,
};
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_utils::math::Vector2D;
use session_support::SessionDesk;

fn mon(name: &str, x: f64, y: f64) -> DeskMonitor {
    DeskMonitor {
        name: name.into(),
        x,
        y,
        disabled: false,
    }
}

fn ws(id: i64, monitor: &str) -> DeskWorkspace {
    DeskWorkspace {
        id,
        monitor: monitor.into(),
    }
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// HyperDE's `DeskTests.MONITORS`.
fn monitors() -> Vec<DeskMonitor> {
    vec![mon("DP-2", 1920.0, 0.0), mon("HDMI-A-2", 0.0, 0.0)]
}

#[test]
fn order_by_position() {
    assert_eq!(
        monitor_order(&[], &monitors()),
        names(&["HDMI-A-2", "DP-2"])
    );
    // Moved to the other side, the saved order gives way to the positions.
    assert_eq!(
        monitor_order(&names(&["DP-2", "HDMI-A-2"]), &monitors()),
        names(&["HDMI-A-2", "DP-2"])
    );
    // One above the other: the upper one first.
    let stacked = vec![mon("B", 0.0, 1080.0), mon("A", 0.0, 0.0)];
    assert_eq!(monitor_order(&[], &stacked), names(&["A", "B"]));
    // A disabled monitor is not connected.
    let mut with_disabled = monitors();
    with_disabled.push(DeskMonitor {
        disabled: true,
        ..mon("X", -1920.0, 0.0)
    });
    assert_eq!(
        monitor_order(&[], &with_disabled),
        names(&["HDMI-A-2", "DP-2"])
    );
    assert_eq!(
        connected_monitors(&with_disabled),
        names(&["HDMI-A-2", "DP-2"])
    );
}

#[test]
fn unplugged_monitor_keeps_its_place() {
    let only_right = vec![mon("DP-2", 0.0, 0.0)];
    assert_eq!(
        monitor_order(&names(&["HDMI-A-2", "DP-2"]), &only_right),
        names(&["HDMI-A-2", "DP-2"])
    );
    // A new monitor takes a free place in its order; those to its right move on.
    let mut three = monitors();
    three.push(mon("NEW", -1920.0, 0.0));
    assert_eq!(
        monitor_order(&names(&["HDMI-A-2", "DP-2"]), &three),
        names(&["NEW", "HDMI-A-2", "DP-2"])
    );
    assert_eq!(
        monitor_order(&names(&["HDMI-A-2", "OLD", "DP-2"]), &three),
        names(&["NEW", "OLD", "HDMI-A-2", "DP-2"])
    );
    // a name saved twice keeps its first place (dict.fromkeys)
    assert_eq!(
        monitor_order(&names(&["OLD", "OLD", "HDMI-A-2"]), &monitors()),
        names(&["OLD", "HDMI-A-2", "DP-2"])
    );
}

fn sorted(mut v: Vec<(i64, i64)>) -> Vec<(i64, i64)> {
    v.sort();
    v
}

#[test]
fn renumbering() {
    let workspaces = vec![
        ws(1, "HDMI-A-2"),
        ws(3, "HDMI-A-2"),
        ws(11, "DP-2"),
        ws(12, "DP-2"),
        ws(-98, "DP-2"),
    ];
    // Swapped: each monitor's workspaces keep their places among its ten.
    let moves = desk_renumbering(
        &names(&["HDMI-A-2", "DP-2"]),
        &names(&["DP-2", "HDMI-A-2"]),
        &workspaces,
        10,
    );
    assert_eq!(sorted(moves), vec![(1, 11), (3, 13), (11, 1), (12, 2)]);
    assert!(
        desk_renumbering(
            &names(&["HDMI-A-2", "DP-2"]),
            &names(&["HDMI-A-2", "DP-2"]),
            &workspaces,
            10
        )
        .is_empty()
    );
    // A workspace of another monitor's ten that waits on a monitor stays.
    let mut visiting = workspaces.clone();
    visiting.push(ws(21, "HDMI-A-2"));
    let order = names(&["HDMI-A-2", "DP-2", "OLD"]);
    assert!(
        !desk_renumbering(&order, &order, &visiting, 10)
            .iter()
            .any(|(s, _)| *s == 21)
    );
    // A workspace belongs to its number's monitor wherever it stands: DP-2's
    // workspace 11, still waiting on HDMI-A-2 when DP-2 comes back on the
    // left, goes with DP-2's ten.
    let waiting = vec![ws(1, "HDMI-A-2"), ws(11, "HDMI-A-2")];
    assert_eq!(
        sorted(desk_renumbering(
            &names(&["HDMI-A-2", "DP-2"]),
            &names(&["DP-2", "HDMI-A-2"]),
            &waiting,
            10
        )),
        vec![(1, 11), (11, 1)]
    );
    // A new monitor in the middle: its workspace (21, the first free one it
    // was given) takes its first free number, 11, which DP-2's moving
    // workspaces leave.
    let new = vec![ws(1, "HDMI-A-2"), ws(11, "DP-2"), ws(21, "NEW")];
    let moves = desk_renumbering(
        &names(&["HDMI-A-2", "DP-2"]),
        &names(&["HDMI-A-2", "NEW", "DP-2"]),
        &new,
        10,
    );
    assert_eq!(sorted(moves), vec![(11, 21), (21, 11)]);
    // no blocks: nothing moves
    assert!(desk_renumbering(&names(&["A"]), &names(&["B"]), &new, 0).is_empty());
}

#[test]
fn renumbering_goes_through_temporary_numbers() {
    let base = i64::from(DESK_TEMPORARY_BASE);
    assert_eq!(base, 1_000_000);
    assert_eq!(
        desk_renumbering_steps(&[(1, 11), (11, 1)]),
        vec![
            (1, base + 11),
            (11, base + 1),
            (base + 11, 11),
            (base + 1, 1)
        ]
    );
}

#[test]
fn placements() {
    let order = names(&["HDMI-A-2", "DP-2"]);
    let workspaces = vec![ws(1, "HDMI-A-2"), ws(12, "HDMI-A-2"), ws(11, "DP-2")];
    assert_eq!(
        desk_placements(&order, &monitors(), &workspaces, 10),
        vec![(12, "DP-2".to_string())]
    );
    // While DP-2 is away its workspaces stay where they were put.
    assert!(desk_placements(&order, &[mon("HDMI-A-2", 0.0, 0.0)], &workspaces, 10).is_empty());
}

#[test]
fn blocks_and_rules() {
    assert_eq!(desk_block(0, 10), 1..11);
    assert_eq!(desk_block(1, 10), 11..21);
    assert_eq!(desk_block(2, 4), 9..13);

    // HyperDE's `test_order_file`: workspace "1" on HDMI-A-2 as its default,
    // "10" on HDMI-A-2, "11" on DP-2 as its default, nothing for "21".
    let rules = desk_rules(&names(&["HDMI-A-2", "DP-2"]), 10);
    assert_eq!(rules.len(), 20);
    let find = |w: &str| rules.iter().find(|r| r.workspace_string == w).cloned();
    let r1 = find("1").unwrap();
    assert_eq!(
        (r1.monitor.as_str(), r1.is_default),
        ("HDMI-A-2", Some(true))
    );
    let r10 = find("10").unwrap();
    assert_eq!((r10.monitor.as_str(), r10.is_default), ("HDMI-A-2", None));
    let r11 = find("11").unwrap();
    assert_eq!((r11.monitor.as_str(), r11.is_default), ("DP-2", Some(true)));
    assert!(find("21").is_none());
}

/// The state file of a test.
fn state_path(tag: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("per-monitor-{}-{tag}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir.join("workspaces-per-monitor")
}

/// The monitor and workspace string of every rule in the workspace rule
/// manager, in order.
fn rule_list() -> Vec<(String, String, Option<bool>)> {
    workspace_rule_mgr()
        .pin()
        .get_all_workspace_rules()
        .iter()
        .map(|r| {
            let r = r.borrow();
            (r.workspace_string.clone(), r.monitor.clone(), r.is_default)
        })
        .collect()
}

/// The numbered workspaces and their monitors' names.
fn workspaces() -> Vec<(u32, String)> {
    let mut v: Vec<(u32, String)> = state()
        .workspaces_copy()
        .iter()
        .filter_map(|w| {
            let id = w.numbered_id()?;
            let m = w.monitor.lock();
            Some((
                id,
                if m.valid() {
                    m.name.get()
                } else {
                    String::new()
                },
            ))
        })
        .collect();
    v.sort();
    v
}

#[test]
fn workspaces_per_monitor_on_the_desktop() {
    let desk = SessionDesk::new(&[("desktop:workspaces_per_monitor", ConfigData::Int(10))]);
    let edp = desk.monitor("eDP-1", Vector2D::new(0.0, 0.0));
    let dp = desk.monitor("DP-1", Vector2D::new(1920.0, 0.0));
    // eDP-1 stands left of DP-1
    edp.position.set(Vector2D::new(0.0, 0.0));
    dp.position.set(Vector2D::new(1920.0, 0.0));
    let w1 = desk.workspace(1, &edp);
    let w2 = desk.workspace(2, &dp);
    desk.show(&edp, &w1);
    desk.show(&dp, &w2);

    let path = state_path("desktop");
    let mgr = PerMonitorWorkspaces::create_with_state_path(Some(path.clone()));
    assert_eq!(mgr.order(), names(&["eDP-1", "DP-1"]));
    // DP-1 is new to the order: its workspace 2 takes DP-1's first free
    // number, 11
    assert_eq!(workspaces(), vec![(1, "eDP-1".into()), (11, "DP-1".into())]);

    // the rules stand before the configured ones
    workspace_rule_mgr().pin().add({
        let mut r =
            hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule::default();
        r.workspace_string = "5".into();
        r.monitor = "DP-1".into();
        r
    });
    mgr.update();
    let rules = rule_list();
    assert_eq!(rules.len(), 21);
    assert_eq!(rules[0], ("1".into(), "eDP-1".into(), Some(true)));
    assert_eq!(rules[9], ("10".into(), "eDP-1".into(), None));
    assert_eq!(rules[10], ("11".into(), "DP-1".into(), Some(true)));
    assert_eq!(rules[19], ("20".into(), "DP-1".into(), None));
    assert_eq!(rules[20], ("5".into(), "DP-1".into(), None));
    assert_eq!(mgr.rules().len(), 20);
    // the binding of workspace 5 is HyperWM's rule (the first one wins)
    assert_eq!(
        workspace_rule_mgr()
            .pin()
            .get_bound_monitor_string_for_ws("5"),
        "eDP-1"
    );

    // HyperDE's hyperde.workspace(output, desk)
    assert_eq!(mgr.workspace_for("eDP-1", 3), Some(3));
    assert_eq!(mgr.workspace_for("DP-1", 3), Some(13));
    assert_eq!(mgr.workspace_for("HDMI-A-1", 3), None);

    // the order is kept
    assert!(path.exists());
    assert_eq!(mgr.read_order(), names(&["eDP-1", "DP-1"]));
    drop(mgr);
    let again = PerMonitorWorkspaces::create_with_state_path(Some(path.clone()));
    assert_eq!(again.read_order(), names(&["eDP-1", "DP-1"]));
    drop(again);
    drop(desk);
}

#[test]
fn a_reload_brings_the_rules_back_and_zero_turns_it_off() {
    let desk = SessionDesk::new(&[("desktop:workspaces_per_monitor", ConfigData::Int(4))]);
    let edp = desk.monitor("eDP-1", Vector2D::new(0.0, 0.0));
    edp.position.set(Vector2D::new(0.0, 0.0));
    let w1 = desk.workspace(1, &edp);
    desk.show(&edp, &w1);
    let mgr = PerMonitorWorkspaces::create_with_state_path(Some(state_path("reload")));
    assert_eq!(rule_list().len(), 4);
    assert_eq!(mgr.workspace_for("eDP-1", 4), Some(4));

    // the configuration's rules replace every rule on a reload; the
    // update after `config.reloaded` (when the event loop is idle) puts
    // them back
    workspace_rule_mgr().pin().clear();
    bus().events.config.reloaded.emit(());
    assert!(
        rule_list().is_empty(),
        "the update waits for the event loop"
    );
    desk.run_for(50);
    assert_eq!(rule_list().len(), 4);
    drop(mgr);
    drop(desk);

    // 0: off; the rules go
    let desk = SessionDesk::new(&[("desktop:workspaces_per_monitor", ConfigData::Int(0))]);
    let edp = desk.monitor("eDP-1", Vector2D::new(0.0, 0.0));
    let w1 = desk.workspace(1, &edp);
    desk.show(&edp, &w1);
    let mgr = PerMonitorWorkspaces::create_with_state_path(Some(state_path("off")));
    assert!(rule_list().is_empty());
    assert!(mgr.order().is_empty());
    assert_eq!(mgr.workspace_for("eDP-1", 1), None);
    assert_eq!(PerMonitorWorkspaces::per_monitor(), 0);
}

#[test]
fn a_new_order_renumbers_the_workspaces_that_moved() {
    // The order was saved the other way round: eDP-1 now stands left of
    // DP-1, so they trade their blocks (HyperDE's test_workspaces_per_monitor).
    let desk = SessionDesk::new(&[("desktop:workspaces_per_monitor", ConfigData::Int(10))]);
    let path = state_path("swap");
    {
        let mgr = PerMonitorWorkspaces::create_with_state_path(Some(path.clone()));
        // no monitors yet: nothing is written; write the old order through a
        // desktop where DP-1 stood left
        let dp = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
        let edp = desk.monitor("eDP-1", Vector2D::new(1920.0, 0.0));
        dp.position.set(Vector2D::new(0.0, 0.0));
        edp.position.set(Vector2D::new(1920.0, 0.0));
        let w1 = desk.workspace(1, &dp);
        desk.show(&dp, &w1);
        let w11 = desk.workspace(11, &edp);
        desk.show(&edp, &w11);
        mgr.update();
        assert_eq!(mgr.read_order(), names(&["DP-1", "eDP-1"]));
        assert_eq!(workspaces(), vec![(1, "DP-1".into()), (11, "eDP-1".into())]);

        // the monitors trade places
        dp.position.set(Vector2D::new(1920.0, 0.0));
        edp.position.set(Vector2D::new(0.0, 0.0));
        mgr.update();
        assert_eq!(mgr.order(), names(&["eDP-1", "DP-1"]));
        assert_eq!(mgr.read_order(), names(&["eDP-1", "DP-1"]));
        // 1 (DP-1's) became 11 and 11 (eDP-1's) became 1, each still on its
        // monitor
        assert_eq!(workspaces(), vec![(1, "eDP-1".into()), (11, "DP-1".into())]);
    }
    drop(desk);
}
