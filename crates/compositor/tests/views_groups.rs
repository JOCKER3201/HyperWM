// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/desktop/view/group.rs: a group's members, the active
// member, adding, removing, swapping, the lock and deny policies and the group
// list. The expected values come from the group's rules and the defaults of
// `group:insert_after_current` (true) and `group:groupbar:disable_when_only`
// (false) in the option table.
//
// Every window is mapped before the group exists: with `group:auto_group`
// (default true) a window mapped while a group member has the focus joins that
// group (desktop-state's global window controller).

mod desktop_state_support;
mod views_support;

use desktop_state_support::{map, test_window_on};
use hyperwm_compositor::desktop::desktop_types::{WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::view::group::{Group, RemoveFromGroupReason, groups};
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use views_support::*;

struct Desk {
    v: Views,
    _monitor: MonitorSp,
    _workspace: WorkspaceSp,
}

fn desk() -> Desk {
    let v = Views::new();
    let monitor = add_monitor("TEST-1", 0, Vector2D::default());
    let workspace = RegularWorkspace::create(
        WorkspaceNumberedId::new(1),
        monitor.clone(),
        String::new(),
        true,
    );
    workspace.set_visible(true);
    monitor.active_workspace.set(workspace.clone());
    focus_state().raw_monitor_focus(monitor.clone());
    Desk {
        v,
        _monitor: monitor,
        _workspace: workspace,
    }
}

impl Desk {
    fn window(&self) -> (Surf, WindowSp) {
        let s = self.v.surface();
        let w = test_window_on("app.test", "Test", None, s.server.clone());
        map(&w);
        (s, w)
    }
}

#[test]
fn group_create_holds_its_first_member() {
    let d = desk();
    let (_s, a) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    assert_eq!(g.size(), 1);
    assert!(g.head() == a && g.tail() == a && g.current() == a && g.next() == a);
    assert!(g.has(&a));
    assert!(a.grouping().group() == g);
    assert!(groups().iter().any(|x| *x == g));
    assert!(g.target().valid());
    assert!(g.from_index(0) == a);
    assert!(g.from_index(1).is_null());
}

#[test]
fn group_add_inserts_after_the_current_member() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let (_sc, c) = d.window();
    let (_sd, dd) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    // insert_after_current: [a, b], b current
    assert_eq!(g.size(), 2);
    assert_eq!(g.get_current_idx(), 1);
    assert!(g.current() == b);
    g.set_current(0);
    g.add(&c, None);
    // after a: [a, c, b]
    assert!(g.from_index(1) == c);
    assert_eq!(g.get_current_idx(), 1);
    // an explicit index
    g.add(&dd, Some(0));
    assert!(g.head() == dd);
    assert_eq!(g.get_current_idx(), 0);
    // adding a member again does nothing
    g.add(&dd, None);
    assert_eq!(g.size(), 4);
}

#[test]
fn group_current_member_is_the_only_one_taking_input() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    assert!(a.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE));
    assert!(!b.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE));
    g.set_current_window(&a);
    assert!(g.current() == a);
    assert!(!a.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE));
    assert!(b.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE));
}

#[test]
fn group_move_current_wraps_around() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let (_sc, c) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    g.add(&c, None);
    // [a, b, c], c current
    assert!(g.current() == c);
    assert!(g.next() == a);
    g.move_current(true);
    assert!(g.current() == a);
    g.move_current(false);
    assert!(g.current() == c);
    g.move_current(false);
    assert!(g.current() == b);
}

#[test]
fn group_swaps_move_the_current_member() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    // [a, b], b current: swapping with the next wraps to the front
    g.swap_with_next();
    assert!(g.head() == b && g.tail() == a);
    assert_eq!(g.get_current_idx(), 0);
    assert!(g.current() == b);
    g.swap_with_last();
    assert!(g.head() == a && g.tail() == b);
    assert_eq!(g.get_current_idx(), 1);
}

#[test]
fn group_remove_adjusts_the_current_member() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let (_sc, c) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    g.add(&c, None);
    // [a, b, c], c current; removing b keeps c current at index 1
    g.remove(&b, Direction::Default, RemoveFromGroupReason::Unknown);
    assert_eq!(g.size(), 2);
    assert!(g.current() == c);
    assert!(!b.grouping().group().valid());
    assert!(!b.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE));
    // removing a window that is not a member does nothing
    g.remove(&b, Direction::Default, RemoveFromGroupReason::Unknown);
    assert_eq!(g.size(), 2);
}

#[test]
fn group_destroy_releases_every_member() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    g.destroy();
    assert_eq!(g.size(), 0);
    assert!(!a.grouping().group().valid());
    assert!(!b.grouping().group().valid());
    let weak = g.downgrade();
    drop(g);
    assert!(weak.expired());
    assert!(!groups().contains(&weak));
}

#[test]
fn group_lock_and_deny_policies() {
    let d = desk();
    let (_sa, a) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    assert!(!g.locked() && !g.denied());
    g.set_locked(true);
    assert!(g.locked());
    g.set_denied(true);
    assert!(g.denied());
    g.set_locked(false);
    assert!(!g.locked() && g.denied());
    g.set_denied(false);
    assert!(!g.denied());
}

#[test]
fn group_replace_member_keeps_the_slot() {
    let d = desk();
    let (_sa, a) = d.window();
    let (_sb, b) = d.window();
    let (_sc, c) = d.window();
    let g = Group::create(vec![a.downgrade()]);
    g.add(&b, None);
    g.replace_member(&a, &c, None, false);
    assert!(g.head() == c);
    assert!(!g.has(&a));
    assert!(!a.grouping().group().valid());
    assert!(c.grouping().group() == g);
    // replacing with a member or a stranger's slot does nothing
    g.replace_member(&a, &b, None, false);
    assert_eq!(g.size(), 2);
}
