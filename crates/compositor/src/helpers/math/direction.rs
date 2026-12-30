// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

/// A direction on the screen.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Direction {
    #[default]
    Default = -1,
    Up = 0,
    Right,
    Down,
    Left,
}

/// Creates a value from char.
pub fn from_char(x: char) -> Direction {
    match x {
        'r' => Direction::Right,
        'l' => Direction::Left,
        't' | 'u' => Direction::Up,
        'b' | 'd' => Direction::Down,
        _ => Direction::Default,
    }
}

/// Converts to string.
pub fn to_string(d: Direction) -> &'static str {
    match d {
        Direction::Up => "up",
        Direction::Down => "down",
        Direction::Left => "left",
        Direction::Right => "right",
        _ => "default",
    }
}
