// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents/tests.rs (`desks_made_here_get_keys_from_tokens_and_are_kept_per_output`,
//   `resolved_desks_are_the_logic_s_resolve_pending_with_the_rules_ranges`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the store is plain data (`DeskStore`) instead of the module's props; the workspaces are `Workspace` values and
// the ranges come from `model::ranges::ranges` over `WorkspaceRule`s instead of the JSON of the shell's
// workspace-rule query. The tests after the marker are HyperWM's own; expected values from the shell's store code.
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12.

use hyperwm_overview::model::WorkspaceRule;
use hyperwm_overview::model::desks::{self as recents_layout, PendingDesk, Workspace};
use hyperwm_overview::model::ranges::{Ranges, ranges};
use hyperwm_overview::model::store::DeskStore;

fn workspace(id: i64, monitor: &str) -> Workspace {
    Workspace {
        id,
        name: Some(id.to_string()),
        monitor: Some(monitor.to_owned()),
    }
}

fn rule(workspace: &str, monitor: &str) -> WorkspaceRule {
    WorkspaceRule {
        workspace: workspace.to_owned(),
        monitor: monitor.to_owned(),
        enabled: true,
    }
}

fn desk(key: &str, token: i64, id: i64, screen: Option<&str>) -> PendingDesk {
    PendingDesk {
        key: key.to_owned(),
        token,
        id,
        screen: screen.map(str::to_owned),
    }
}

#[test]
fn desks_made_here_get_keys_from_tokens_and_are_kept_per_output() {
    let mut store = DeskStore::default();
    assert_eq!(store.add_desk("DP-1", 3), "new:1");
    assert_eq!(store.add_desk("DP-1", 4), "new:2");
    assert_eq!(store.add_desk("DP-2", 11), "new:3");
    assert_eq!(store.next_desk_token, 4);
    let desks = &store.pending_desks;
    assert_eq!(
        desks["DP-1"],
        [
            PendingDesk {
                key: "new:1".into(),
                token: 1,
                id: 3,
                screen: None
            },
            PendingDesk {
                key: "new:2".into(),
                token: 2,
                id: 4,
                screen: None
            },
        ]
    );
    // keepDeskNumber: only when the number differs.
    store.keep_desk_number("DP-1", "new:2", 7);
    assert_eq!(store.pending_desks["DP-1"][1].id, 7);
    store.keep_desk_number("DP-1", "new:9", 8);
    assert_eq!(store.pending_desks["DP-1"][1].id, 7);
    // removeDesk, clearDesks.
    store.remove_desk("DP-1", "new:1");
    assert_eq!(store.pending_desks["DP-1"].len(), 1);
    store.remove_desk("DP-1", "new:1");
    store.remove_desk("NONE", "new:1");
    store.clear_desks("DP-2");
    assert!(store.pending_desks["DP-2"].is_empty());
    store.clear_desks("NONE");
    assert!(!store.pending_desks.contains_key("NONE"));
}

#[test]
fn resolved_desks_are_the_logic_s_resolve_pending_with_the_rules_ranges() {
    let mut store = DeskStore::default();
    let workspaces = vec![
        workspace(1, "DP-1"),
        workspace(3, "DP-2"),
        workspace(11, "DP-2"),
    ];
    let ranges = ranges(&[
        rule("1", "DP-1"),
        rule("10", "DP-1"),
        rule("11", "DP-2"),
        rule("20", "DP-2"),
    ]);
    store.add_desk("DP-2", 12);
    store.add_desk("DP-1", 3);
    store.add_desk("DP-1", 2);
    assert_eq!(
        workspaces[0],
        Workspace {
            id: 1,
            name: Some("1".into()),
            monitor: Some("DP-1".into())
        }
    );
    let entries = vec![
        PendingDesk {
            key: "new:1".into(),
            token: 1,
            id: 12,
            screen: Some("DP-2".into()),
        },
        PendingDesk {
            key: "new:2".into(),
            token: 2,
            id: 3,
            screen: Some("DP-1".into()),
        },
        PendingDesk {
            key: "new:3".into(),
            token: 3,
            id: 2,
            screen: Some("DP-1".into()),
        },
    ];
    let range_of = |screen: Option<&str>| screen.and_then(|screen| ranges.get(screen).copied());
    let expected = recents_layout::resolve_pending(&workspaces, &entries, Some(&range_of));
    let resolved = store.resolved(&workspaces, &ranges);
    let mut flat: Vec<PendingDesk> = resolved.values().flatten().cloned().collect();
    flat.sort_by_key(|entry| entry.token);
    assert_eq!(flat, expected);
    // Desk 3 is taken by DP-2's workspace: DP-1's desk shows as the lowest free number of its range.
    let dp1 = &resolved["DP-1"];
    assert_eq!(dp1.iter().find(|e| e.key == "new:2").unwrap().id, 4);
    assert_eq!(dp1.iter().find(|e| e.key == "new:3").unwrap().id, 2);
    assert_eq!(DeskStore::all_pending(&resolved).len(), 3);
}

// ---- HyperWM's own tests ---------------------------------------------------------------------------------------------

#[test]
fn a_new_store_has_no_desks_and_its_first_token_is_one() {
    let store = DeskStore::default();
    assert!(store.pending_desks.is_empty());
    assert_eq!(store.next_desk_token, 1);
    assert!(store.resolved(&[], &Ranges::default()).is_empty());
    assert!(DeskStore::all_pending(&store.resolved(&[], &Ranges::default())).is_empty());
}

#[test]
fn the_token_is_shared_by_every_output_and_never_reused() {
    let mut store = DeskStore::default();
    assert_eq!(store.add_desk("DP-1", 2), "new:1");
    assert_eq!(store.add_desk("DP-2", 12), "new:2");
    store.remove_desk("DP-1", "new:1");
    store.remove_desk("DP-2", "new:2");
    assert_eq!(
        store.add_desk("DP-1", 2),
        "new:3",
        "removed tokens come no more"
    );
    assert_eq!(store.next_desk_token, 4);
    assert_eq!(store.pending_desks["DP-1"][0].token, 3);
    assert_eq!(store.pending_desks["DP-1"][0].screen, None);
}

#[test]
fn keep_desk_number_changes_only_the_named_output_and_key() {
    let mut store = DeskStore::default();
    store.add_desk("DP-1", 3);
    store.add_desk("DP-2", 13);
    // The key exists on DP-1 only: DP-2's list is left alone.
    store.keep_desk_number("DP-2", "new:1", 9);
    assert_eq!(store.pending_desks["DP-1"][0].id, 3);
    assert_eq!(store.pending_desks["DP-2"][0].id, 13);
    // The same number again changes nothing; another one does.
    let before = store.clone();
    store.keep_desk_number("DP-1", "new:1", 3);
    assert_eq!(store, before);
    store.keep_desk_number("DP-1", "new:1", 5);
    assert_eq!(store.pending_desks["DP-1"][0].id, 5);
    // An unknown output is ignored.
    store.keep_desk_number("DP-9", "new:1", 6);
    assert_eq!(store.pending_desks["DP-1"][0].id, 5);
}

#[test]
fn removing_a_desk_keeps_the_others_in_their_order_and_an_empty_list_stays() {
    let mut store = DeskStore::default();
    for id in [3, 4, 5] {
        store.add_desk("DP-1", id);
    }
    store.remove_desk("DP-1", "new:2");
    let keys: Vec<&str> = store.pending_desks["DP-1"]
        .iter()
        .map(|e| e.key.as_str())
        .collect();
    assert_eq!(keys, ["new:1", "new:3"]);
    store.remove_desk("DP-1", "new:1");
    store.remove_desk("DP-1", "new:3");
    assert!(store.pending_desks["DP-1"].is_empty());
    assert!(store.pending_desks.contains_key("DP-1"));
}

#[test]
fn clearing_an_output_leaves_the_others_and_the_token() {
    let mut store = DeskStore::default();
    store.add_desk("DP-1", 3);
    store.add_desk("DP-1", 4);
    store.add_desk("DP-2", 13);
    store.clear_desks("DP-1");
    assert!(store.pending_desks["DP-1"].is_empty());
    assert_eq!(store.pending_desks["DP-2"].len(), 1);
    assert_eq!(store.next_desk_token, 4);
}

#[test]
fn resolved_entries_carry_their_screen_and_are_grouped_by_output_in_token_order() {
    let mut store = DeskStore::default();
    store.add_desk("DP-2", 12);
    store.add_desk("DP-1", 3);
    store.add_desk("DP-2", 13);
    let resolved = store.resolved(&[], &Ranges::default());
    assert_eq!(resolved["DP-1"], [desk("new:2", 2, 3, Some("DP-1"))]);
    assert_eq!(
        resolved["DP-2"],
        [
            desk("new:1", 1, 12, Some("DP-2")),
            desk("new:3", 3, 13, Some("DP-2"))
        ]
    );
    // The stored entries keep `screen: None`.
    assert_eq!(store.pending_desks["DP-2"][0].screen, None);
    // `all_pending` lists the outputs in name order, each in token order.
    assert_eq!(
        DeskStore::all_pending(&resolved)
            .iter()
            .map(|entry| entry.key.as_str())
            .collect::<Vec<_>>(),
        ["new:2", "new:1", "new:3"]
    );
}

#[test]
fn a_desk_whose_workspace_exists_on_its_output_leaves_the_resolved_set() {
    let mut store = DeskStore::default();
    store.add_desk("DP-1", 2);
    store.add_desk("DP-1", 3);
    let resolved = store.resolved(&[workspace(2, "DP-1")], &Ranges::default());
    assert_eq!(resolved["DP-1"], [desk("new:2", 2, 3, Some("DP-1"))]);
    // With both made, no output has an entry any more.
    let none = store.resolved(
        &[workspace(2, "DP-1"), workspace(3, "DP-1")],
        &Ranges::default(),
    );
    assert!(none.is_empty());
    // The store itself keeps them until someone removes them.
    assert_eq!(store.pending_desks["DP-1"].len(), 2);
}

#[test]
fn a_displaced_desk_takes_the_lowest_free_number_of_its_outputs_range() {
    let mut store = DeskStore::default();
    store.add_desk("DP-2", 12);
    let workspaces = [
        workspace(12, "DP-1"),
        workspace(11, "DP-2"),
        workspace(1, "DP-1"),
    ];
    let with_range = ranges(&[rule("11", "DP-2"), rule("20", "DP-2")]);
    assert_eq!(store.resolved(&workspaces, &with_range)["DP-2"][0].id, 13);
    // Without a range for its output: the lowest free number from 1.
    assert_eq!(
        store.resolved(&workspaces, &Ranges::default())["DP-2"][0].id,
        2
    );
    // A range of another output does not apply.
    let other = ranges(&[rule("1", "DP-1"), rule("10", "DP-1")]);
    assert_eq!(store.resolved(&workspaces, &other)["DP-2"][0].id, 2);
}
