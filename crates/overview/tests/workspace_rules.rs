// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/core/workspace_rules.rs (the tests `ranges`, `rules_that_count_for_nothing`,
//   `add_desk_within_the_monitors_range`, `new_desk_numbers_within_the_range`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the shell's JSON cases (the JSON workspace-rule query) are `WorkspaceRule` values here (docs/OVERVIEW.md section 1
// item 8); the shell's two cases of text that is no rule list (`"not json"`, `"{}"`) have no counterpart, since the
// compositor hands over a list. The tests after the marker are HyperWM's own; expected values from the shell's counting
// rule.
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12.

use hyperwm_overview::model::WorkspaceRule;
use hyperwm_overview::model::desks::{self as layout, PendingDesk, Side, Workspace};
use hyperwm_overview::model::ranges::{self as rules, Range, Ranges};

// [workspace, monitor, enabled] as the configured `workspace-rules` list gives them.
fn rule_list(list: &[(&str, &str, bool)]) -> Vec<WorkspaceRule> {
    list.iter()
        .map(|(workspace, monitor, enabled)| WorkspaceRule {
            workspace: (*workspace).to_string(),
            monitor: (*monitor).to_string(),
            enabled: *enabled,
        })
        .collect()
}

fn range(first: i64, last: i64) -> Range {
    Range { first, last }
}

#[test]
fn ranges() {
    // The shell's first rule also had `"default": true`, a field no one reads.
    let list = rule_list(&[
        ("1", "HDMI-A-2", true),
        ("2", "HDMI-A-2", true),
        ("10", "HDMI-A-2", true),
        ("11", "DP-2", true),
        ("20", "DP-2", true),
    ]);
    assert_eq!(
        rules::ranges(&list),
        Ranges(vec![
            ("HDMI-A-2".to_string(), range(1, 10)),
            ("DP-2".to_string(), range(11, 20))
        ])
    );
    assert_eq!(rules::ranges(&list).get("DP-2"), Some(&range(11, 20)));
}

#[test]
fn rules_that_count_for_nothing() {
    // A selector, a rule without a monitor (a layout of the user's), a disabled one, a name.
    let list = rule_list(&[
        ("m[HDMI-A-2]", "HDMI-A-2", true),
        ("3", "", true),
        ("4", "DP-2", false),
        ("name:web", "DP-2", true),
    ]);
    assert_eq!(rules::ranges(&list), Ranges::default());
    // No rules at all (the shell's other two cases were text that is no list of rules).
    assert_eq!(rules::ranges(&[]), Ranges::default());
}

fn row(ids: &[i64]) -> Vec<i64> {
    ids.to_vec()
}

fn workspace(id: i64, name: Option<&str>, monitor: Option<&str>) -> Workspace {
    Workspace {
        id,
        name: name.map(String::from),
        monitor: monitor.map(String::from),
    }
}

fn pending(id: i64) -> PendingDesk {
    PendingDesk {
        id,
        ..PendingDesk::default()
    }
}

#[test]
fn add_desk_within_the_monitors_range() {
    let second = range(11, 20);
    let side = |desks: &[i64], workspaces: &[Workspace], side, range: Option<&Range>| {
        layout::side_desk_id(desks, workspaces, &[], side, range)
    };
    assert_eq!(side(&row(&[12, 11]), &[], Side::Right, Some(&second)), 13);
    assert_eq!(
        side(&row(&[12, 11]), &[], Side::Left, Some(&second)),
        0,
        "the second monitor's row starts at 11"
    );
    assert_eq!(
        side(&row(&[20, 19]), &[], Side::Right, Some(&second)),
        0,
        "and ends at 20"
    );
    assert_eq!(side(&[], &[], Side::Right, Some(&second)), 11);
    // The other monitor's workspaces take nothing from this one's numbers.
    assert_eq!(
        side(
            &row(&[11]),
            &[workspace(1, Some("1"), None), workspace(2, Some("2"), None)],
            Side::Right,
            Some(&second)
        ),
        12
    );
    // A desk of another monitor's ten waiting here (its monitor unplugged) is not the row's end.
    assert_eq!(
        side(&row(&[22, 21, 12, 11]), &[], Side::Right, Some(&second)),
        13
    );
    // Without a range, 1 to 10 as before.
    assert_eq!(side(&row(&[12]), &[], Side::Right, None), 0);
}

#[test]
fn new_desk_numbers_within_the_range() {
    let second = range(11, 20);
    let workspaces = [
        workspace(1, None, Some("HDMI-A-2")),
        workspace(11, None, Some("DP-2")),
    ];
    assert_eq!(
        layout::new_workspace_id(&workspaces, &[], Some(&second)),
        12
    );
    assert_eq!(
        layout::new_workspace_id(&workspaces, &[pending(12)], Some(&second)),
        13
    );
    assert_eq!(layout::new_workspace_id(&workspaces, &[], None), 2);
    // A full range gives the lowest free number from 1.
    let full: Vec<Workspace> = (11..=20)
        .map(|id| workspace(id, None, Some("DP-2")))
        .collect();
    assert_eq!(layout::new_workspace_id(&full, &[], Some(&second)), 1);
    // A displaced desk takes its own monitor's lowest free number.
    let entries = [PendingDesk {
        key: "new:1".to_string(),
        token: 1,
        id: 12,
        screen: Some("DP-2".to_string()),
    }];
    let taken = [
        workspace(12, None, Some("HDMI-A-2")),
        workspace(11, None, Some("DP-2")),
    ];
    let range_of = |screen: Option<&str>| (screen == Some("DP-2")).then_some(second);
    assert_eq!(
        layout::resolve_pending(&taken, &entries, Some(&range_of))[0].id,
        13
    );
}

// ---- HyperWM's own tests ---------------------------------------------------------------------------------------------

#[test]
fn the_ranges_are_the_lowest_and_highest_number_per_monitor_whatever_the_order() {
    let list = rule_list(&[
        ("5", "DP-1", true),
        ("3", "DP-1", true),
        ("9", "DP-1", true),
        ("4", "DP-1", true),
    ]);
    assert_eq!(
        rules::ranges(&list),
        Ranges(vec![("DP-1".to_string(), range(3, 9))])
    );
}

#[test]
fn monitors_come_in_the_order_their_first_counting_rule_names_them() {
    let list = rule_list(&[
        ("7", "DP-2", true),
        ("3", "HDMI-A-1", true),
        ("2", "DP-2", true),
        ("1", "DP-3", true),
        ("9", "HDMI-A-1", true),
    ]);
    let ranges = rules::ranges(&list);
    assert_eq!(
        ranges
            .0
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        ["DP-2", "HDMI-A-1", "DP-3"]
    );
    assert_eq!(ranges.get("DP-2"), Some(&range(2, 7)));
    assert_eq!(ranges.get("HDMI-A-1"), Some(&range(3, 9)));
    assert_eq!(ranges.get("DP-3"), Some(&range(1, 1)));
    assert_eq!(ranges.get("DP-9"), None);
}

#[test]
fn a_rule_that_does_not_count_does_not_name_its_monitor_first() {
    // The disabled rule on DP-1 comes first but counts for nothing: DP-2 is the first monitor.
    let list = rule_list(&[
        ("2", "DP-1", false),
        ("1", "DP-2", true),
        ("6", "DP-1", true),
    ]);
    let ranges = rules::ranges(&list);
    assert_eq!(
        ranges.0,
        [
            ("DP-2".to_string(), range(1, 1)),
            ("DP-1".to_string(), range(6, 6))
        ]
    );
}

#[test]
fn only_all_digit_numbers_above_zero_count() {
    let list = rule_list(&[
        ("0", "DP-1", true),
        ("00", "DP-1", true),
        ("-1", "DP-1", true),
        ("+2", "DP-1", true),
        ("1 ", "DP-1", true),
        (" 1", "DP-1", true),
        ("1.5", "DP-1", true),
        ("1a", "DP-1", true),
        ("", "DP-1", true),
        // Not ASCII digits: `\d` is ASCII in JavaScript.
        ("\u{0663}", "DP-1", true),
        ("\u{ff11}", "DP-1", true),
    ]);
    assert_eq!(rules::ranges(&list), Ranges::default());
}

#[test]
fn leading_zeros_do_not_matter_and_huge_numbers_saturate() {
    let list = rule_list(&[("007", "DP-1", true), ("012", "DP-1", true)]);
    assert_eq!(rules::ranges(&list).get("DP-1"), Some(&range(7, 12)));
    // More digits than an i64 holds: the shell's `as i64` of the number saturates.
    let huge = rule_list(&[("99999999999999999999999", "DP-1", true)]);
    assert_eq!(
        rules::ranges(&huge).get("DP-1"),
        Some(&range(i64::MAX, i64::MAX))
    );
}

#[test]
fn a_disabled_rule_or_one_without_a_monitor_changes_no_bound() {
    let list = rule_list(&[
        ("5", "DP-1", true),
        ("1", "DP-1", false),
        ("99", "", true),
        ("8", "DP-1", true),
    ]);
    assert_eq!(rules::ranges(&list).get("DP-1"), Some(&range(5, 8)));
    assert_eq!(rules::ranges(&list).0.len(), 1);
}

#[test]
fn the_lookup_and_emptiness() {
    assert!(Ranges::default().is_empty());
    let ranges = Ranges(vec![("DP-1".to_string(), range(1, 10))]);
    assert!(!ranges.is_empty());
    assert_eq!(ranges.get("DP-1"), Some(&range(1, 10)));
    assert_eq!(ranges.get(""), None);
}
