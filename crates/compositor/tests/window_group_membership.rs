// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_compositor::desktop::view::window::window_group_membership::*;

#[test]
fn window_group_membership_preserves_numeric_rule_flags() {
    assert_eq!(GROUP_NONE, 0);
    assert_eq!(GROUP_SET, 1);
    assert_eq!(GROUP_SET_ALWAYS, 2);
    assert_eq!(GROUP_BARRED, 4);
    assert_eq!(GROUP_LOCK, 8);
    assert_eq!(GROUP_LOCK_ALWAYS, 16);
    assert_eq!(GROUP_INVADE, 32);
    assert_eq!(GROUP_OVERRIDE, 64);
    assert_eq!(GROUP_DENY, 128);
}

#[test]
fn window_group_membership_parses_and_accumulates_rules() {
    let mut rules = parse_group_rules("group set always", GROUP_NONE);
    rules = parse_group_rules("group lock always invade barred deny", rules);

    assert_eq!(
        rules,
        GROUP_SET
            | GROUP_SET_ALWAYS
            | GROUP_BARRED
            | GROUP_LOCK
            | GROUP_LOCK_ALWAYS
            | GROUP_INVADE
            | GROUP_DENY
    );
    assert_eq!(
        parse_group_rules("group new", GROUP_NONE),
        GROUP_SET | GROUP_BARRED
    );
}

#[test]
fn window_group_membership_override_and_unset_make_rules_sticky() {
    assert_eq!(
        parse_group_rules("group override lock", GROUP_SET | GROUP_DENY),
        GROUP_OVERRIDE | GROUP_LOCK
    );

    let unset = parse_group_rules("group unset lock", GROUP_SET | GROUP_DENY);
    assert_eq!(unset, GROUP_OVERRIDE);
    assert_eq!(parse_group_rules("group set lock", unset), GROUP_OVERRIDE);
}

#[test]
fn window_group_membership_bare_group_does_not_change_rules() {
    assert_eq!(parse_group_rules(" group ", GROUP_DENY), GROUP_DENY);
}
