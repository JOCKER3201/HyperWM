// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::desktop::rule::match_engine::match_engine::IMatchEngine;
use hyperwm_compositor::desktop::rule::match_engine::tag_match_engine::TagMatchEngine;
use hyperwm_compositor::helpers::tag_keeper::TagKeeper;

#[test]
fn tag_match_engine_matches_existing_tag() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", false);

    let engine = TagMatchEngine::new("myTag");
    assert!(engine.match_keeper(&keeper));
}

#[test]
fn tag_match_engine_does_not_match_missing_tag() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("otherTag", false);

    let engine = TagMatchEngine::new("myTag");
    assert!(!engine.match_keeper(&keeper));
}

#[test]
fn tag_match_engine_empty_keeper() {
    let keeper = TagKeeper::default();

    let engine = TagMatchEngine::new("myTag");
    assert!(!engine.match_keeper(&keeper));
}

#[test]
fn tag_match_engine_negative_tag_matching() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", false);

    let negative = TagMatchEngine::new("negative:myTag");
    assert!(!negative.match_keeper(&keeper));

    let negative_other = TagMatchEngine::new("negative:otherTag");
    assert!(negative_other.match_keeper(&keeper));
}

#[test]
fn tag_match_engine_dynamic_tag_matches_without_strict() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", true); // dynamic adds "*" suffix

    let engine = TagMatchEngine::new("myTag");
    assert!(engine.match_keeper(&keeper));
}

#[test]
fn tag_match_engine_case_sensitive() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("MyTag", false);

    let lower = TagMatchEngine::new("mytag");
    assert!(!lower.match_keeper(&keeper));

    let exact = TagMatchEngine::new("MyTag");
    assert!(exact.match_keeper(&keeper));
}

#[test]
fn tag_match_engine_tag_removal() {
    let mut keeper = TagKeeper::default();
    keeper.apply_tag("myTag", false);
    keeper.apply_tag("-myTag", false);

    let engine = TagMatchEngine::new("myTag");
    assert!(!engine.match_keeper(&keeper));
}
