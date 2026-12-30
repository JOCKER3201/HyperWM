// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::desktop::rule::match_engine::match_engine::IMatchEngine;
use hyperwm_compositor::desktop::rule::match_engine::regex_match_engine::RegexMatchEngine;

#[test]
fn regex_match_engine_exact_match() {
    let engine = RegexMatchEngine::new("firefox");
    assert!(engine.match_string("firefox"));
    assert!(!engine.match_string("Firefox"));
    assert!(!engine.match_string("firefox2"));
}

#[test]
fn regex_match_engine_wildcard_pattern() {
    let engine = RegexMatchEngine::new("fire.*");
    assert!(engine.match_string("firefox"));
    assert!(engine.match_string("firewall"));
    assert!(!engine.match_string("ice"));
}

#[test]
fn regex_match_engine_full_match_required() {
    let engine = RegexMatchEngine::new("fire");
    assert!(engine.match_string("fire"));
    assert!(!engine.match_string("firefox"));
    assert!(!engine.match_string("campfire"));
}

#[test]
fn regex_match_engine_character_class() {
    let engine = RegexMatchEngine::new("kitty_[ABC]");
    assert!(engine.match_string("kitty_A"));
    assert!(engine.match_string("kitty_B"));
    assert!(engine.match_string("kitty_C"));
    assert!(!engine.match_string("kitty_D"));
}

#[test]
fn regex_match_engine_negative_prefix() {
    let engine = RegexMatchEngine::new("negative:firefox");
    assert!(!engine.match_string("firefox"));
    assert!(engine.match_string("chromium"));
    assert!(engine.match_string("anything"));
}

#[test]
fn regex_match_engine_negative_with_wildcard() {
    let engine = RegexMatchEngine::new("negative:.*\\.tmp");
    assert!(!engine.match_string("file.tmp"));
    assert!(engine.match_string("file.txt"));
    assert!(engine.match_string("file.cpp"));
}

#[test]
fn regex_match_engine_empty_pattern() {
    let engine = RegexMatchEngine::new("");
    assert!(engine.match_string(""));
    assert!(!engine.match_string("anything"));
}

#[test]
fn regex_match_engine_dot_matches_single_char() {
    let engine = RegexMatchEngine::new("a.c");
    assert!(engine.match_string("abc"));
    assert!(engine.match_string("axc"));
    assert!(!engine.match_string("ac"));
    assert!(!engine.match_string("abbc"));
}

#[test]
fn regex_match_engine_alternation() {
    let engine = RegexMatchEngine::new("cat|dog");
    assert!(engine.match_string("cat"));
    assert!(engine.match_string("dog"));
    assert!(!engine.match_string("bird"));
}
