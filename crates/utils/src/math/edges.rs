// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The flag set is hand-written (the crate has no bitflags dependency); the edge
// values are associated constants of `Edges`.

use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, BitXor, BitXorAssign};

/// Flag set of box edges.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct Edges {
    pub edges: u8,
}

impl Edges {
    pub const NONE: Edges = Edges { edges: 0 };
    pub const TOP: Edges = Edges { edges: 1 };
    pub const LEFT: Edges = Edges { edges: 2 };
    pub const BOTTOM: Edges = Edges { edges: 4 };
    pub const RIGHT: Edges = Edges { edges: 8 };

    pub const fn new(edges: u8) -> Edges {
        Edges { edges }
    }

    /// @return if the edge set contains the top edge.
    pub fn top(&self) -> bool {
        self.edges & Self::TOP.edges != 0
    }

    /// @return if the edge set contains the left edge.
    pub fn left(&self) -> bool {
        self.edges & Self::LEFT.edges != 0
    }

    /// @return if the edge set contains the bottom edge.
    pub fn bottom(&self) -> bool {
        self.edges & Self::BOTTOM.edges != 0
    }

    /// @return if the edge set contains the right edge.
    pub fn right(&self) -> bool {
        self.edges & Self::RIGHT.edges != 0
    }

    fn set_bit(&mut self, bit: u8, on: bool) {
        self.edges = (self.edges & !bit) | (bit * on as u8);
    }

    /// @param top The state the top edge should be set to.
    pub fn set_top(&mut self, top: bool) {
        self.set_bit(Self::TOP.edges, top);
    }

    /// @param left The state the left edge should be set to.
    pub fn set_left(&mut self, left: bool) {
        self.set_bit(Self::LEFT.edges, left);
    }

    /// @param bottom The state the bottom edge should be set to.
    pub fn set_bottom(&mut self, bottom: bool) {
        self.set_bit(Self::BOTTOM.edges, bottom);
    }

    /// @param right The state the right edge should be set to.
    pub fn set_right(&mut self, right: bool) {
        self.set_bit(Self::RIGHT.edges, right);
    }
}

impl From<u8> for Edges {
    fn from(edges: u8) -> Edges {
        Edges { edges }
    }
}

impl BitOr for Edges {
    type Output = Edges;
    fn bitor(self, other: Edges) -> Edges {
        Edges::new(self.edges | other.edges)
    }
}

impl BitAnd for Edges {
    type Output = Edges;
    fn bitand(self, other: Edges) -> Edges {
        Edges::new(self.edges & other.edges)
    }
}

impl BitXor for Edges {
    type Output = Edges;
    fn bitxor(self, other: Edges) -> Edges {
        Edges::new(self.edges ^ other.edges)
    }
}

impl BitOrAssign for Edges {
    fn bitor_assign(&mut self, other: Edges) {
        self.edges = (*self | other).edges;
    }
}

impl BitAndAssign for Edges {
    fn bitand_assign(&mut self, other: Edges) {
        self.edges = (*self & other).edges;
    }
}

impl BitXorAssign for Edges {
    fn bitxor_assign(&mut self, other: Edges) {
        self.edges = (*self ^ other).edges;
    }
}
