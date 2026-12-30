// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::collections::BTreeSet;

use hyperwm_compositor::helpers::tag_keeper::TagKeeper;

fn set(tags: &[&str]) -> BTreeSet<String> {
    tags.iter().map(|t| t.to_string()).collect()
}

// --- apply_tag: set with + prefix ---

#[test]
fn tag_keeper_apply_tag_set_adds_tag() {
    let mut keeper = TagKeeper::default();
    assert!(keeper.apply_tag("+myTag", false));
    assert!(keeper.is_tagged("myTag", false));
}

#[test]
fn tag_keeper_apply_tag_set_returns_false_if_already_set() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    assert!(!keeper.apply_tag("+myTag", false));
}

// --- apply_tag: unset with - prefix ---

#[test]
fn tag_keeper_apply_tag_unset_removes_tag() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    assert!(keeper.apply_tag("-myTag", false));
    assert!(!keeper.is_tagged("myTag", false));
}

#[test]
fn tag_keeper_apply_tag_unset_returns_false_if_not_set() {
    let mut keeper = TagKeeper::default();
    assert!(!keeper.apply_tag("-myTag", false));
}

// --- apply_tag: toggle without prefix ---

#[test]
fn tag_keeper_apply_tag_toggle_sets_when_absent() {
    let mut keeper = TagKeeper::default();
    assert!(keeper.apply_tag("myTag", false));
    assert!(keeper.is_tagged("myTag", false));
}

#[test]
fn tag_keeper_apply_tag_toggle_unsets_when_present() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    assert!(keeper.apply_tag("myTag", false));
    assert!(!keeper.is_tagged("myTag", false));
}

// --- apply_tag: dynamic tags ---

#[test]
fn tag_keeper_apply_tag_dynamic_appends_star() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", true);
    assert!(keeper.get_tags().contains("myTag*"));
    assert!(!keeper.get_tags().contains("myTag"));
}

#[test]
fn tag_keeper_apply_tag_dynamic_does_not_double_append_star() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag*", true);
    assert!(keeper.get_tags().contains("myTag*"));
    assert!(!keeper.get_tags().contains("myTag**"));
}

#[test]
fn tag_keeper_apply_tag_dynamic_set_strips_prefix() {
    for tag in ["+myTag", "+myTag*"] {
        let mut keeper = TagKeeper::default();
        assert!(keeper.apply_tag(tag, true));
        assert_eq!(*keeper.get_tags(), set(&["myTag*"]));
        assert!(!keeper.apply_tag(tag, true));
    }
}

#[test]
fn tag_keeper_apply_tag_dynamic_unset_preserves_static_tag() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    keeper.apply_tag("+myTag", true);

    assert!(keeper.apply_tag("-myTag", true));
    assert_eq!(*keeper.get_tags(), set(&["myTag"]));
}

// --- is_tagged: basic matching ---

#[test]
fn tag_keeper_is_tagged_returns_false_when_empty() {
    let keeper = TagKeeper::default();
    assert!(!keeper.is_tagged("myTag", false));
}

#[test]
fn tag_keeper_is_tagged_exact_match() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    assert!(keeper.is_tagged("myTag", false));
    assert!(!keeper.is_tagged("otherTag", false));
}

// --- is_tagged: dynamic (star) matching ---

#[test]
fn tag_keeper_is_tagged_matches_dynamic_when_not_strict() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", true); // stores "myTag*"
    assert!(keeper.is_tagged("myTag", false));
}

#[test]
fn tag_keeper_is_tagged_strict_does_not_match_dynamic() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", true); // stores "myTag*"
    assert!(!keeper.is_tagged("myTag", true));
}

#[test]
fn tag_keeper_is_tagged_strict_matches_exact() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    assert!(keeper.is_tagged("myTag", true));
}

// --- is_tagged: negative prefix ---

#[test]
fn tag_keeper_is_tagged_negative_inverts_result() {
    let mut keeper = TagKeeper::default();
    assert!(keeper.is_tagged("negative:myTag", false));

    keeper.apply_tag("+myTag", false);
    assert!(!keeper.is_tagged("negative:myTag", false));
}

#[test]
fn tag_keeper_is_tagged_negative_with_dynamic() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", true); // stores "myTag*"
    assert!(!keeper.is_tagged("negative:myTag", false));
}

// --- remove_dynamic_tag ---

#[test]
fn tag_keeper_remove_dynamic_tag_removes_star_variant() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", true); // stores "myTag*"
    assert!(keeper.remove_dynamic_tag("myTag"));
    assert!(!keeper.is_tagged("myTag", false));
}

#[test]
fn tag_keeper_remove_dynamic_tag_returns_false_if_no_dynamic() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false); // stores "myTag" (not dynamic)
    assert!(!keeper.remove_dynamic_tag("myTag"));
    assert!(keeper.is_tagged("myTag", false)); // static tag untouched
}

#[test]
fn tag_keeper_remove_dynamic_tag_on_empty() {
    let mut keeper = TagKeeper::default();
    assert!(!keeper.remove_dynamic_tag("myTag"));
}

#[test]
fn tag_keeper_remove_dynamic_tag_preserves_static_namesake() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+myTag", false);
    keeper.apply_tag("+myTag", true);

    assert!(keeper.remove_dynamic_tag("myTag"));
    assert_eq!(*keeper.get_tags(), set(&["myTag"]));
}

// --- get_tags ---

#[test]
fn tag_keeper_get_tags_returns_all_stored_tags() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("+a", false);
    keeper.apply_tag("+b", false);
    keeper.apply_tag("c", true);

    let tags = keeper.get_tags();
    assert_eq!(tags.len(), 3);
    assert!(tags.contains("a"));
    assert!(tags.contains("b"));
    assert!(tags.contains("c*"));
}
