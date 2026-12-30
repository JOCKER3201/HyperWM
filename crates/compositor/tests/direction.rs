// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::math::direction::{Direction, from_char, to_string};

#[test]
fn helpers_direction_from_char_valid() {
    assert_eq!(from_char('r'), Direction::Right);
    assert_eq!(from_char('l'), Direction::Left);
    assert_eq!(from_char('u'), Direction::Up);
    assert_eq!(from_char('d'), Direction::Down);
    assert_eq!(from_char('t'), Direction::Up);
    assert_eq!(from_char('b'), Direction::Down);
}

#[test]
fn helpers_direction_from_char_invalid() {
    assert_eq!(from_char('x'), Direction::Default);
    assert_eq!(from_char('z'), Direction::Default);
    assert_eq!(from_char('0'), Direction::Default);
    assert_eq!(from_char(' '), Direction::Default);
    assert_eq!(from_char('\0'), Direction::Default);
}

#[test]
fn helpers_direction_to_string() {
    assert_eq!(to_string(Direction::Up), "up");
    assert_eq!(to_string(Direction::Down), "down");
    assert_eq!(to_string(Direction::Left), "left");
    assert_eq!(to_string(Direction::Right), "right");
    assert_eq!(to_string(Direction::Default), "default");
}

#[test]
fn helpers_direction_from_char_to_string() {
    assert_eq!(to_string(from_char('r')), "right");
    assert_eq!(to_string(from_char('l')), "left");
    assert_eq!(to_string(from_char('u')), "up");
    assert_eq!(to_string(from_char('d')), "down");
    assert_eq!(to_string(from_char('t')), "up");
    assert_eq!(to_string(from_char('b')), "down");
    assert_eq!(to_string(from_char('x')), "default");
}
