// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_utils::math::Vector2D;

/// The floating offset source.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FloatingOffsetSource {
    #[default]
    Window = 0,
    Workspace,
}

/// The floating offset.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FloatingOffset {
    /// The value.
    value: Vector2D,
    /// The source.
    source: FloatingOffsetSource,
}

impl FloatingOffset {
    /// The value.
    pub fn value(&self) -> Vector2D {
        self.value
    }

    /// The source.
    pub fn source(&self) -> FloatingOffsetSource {
        self.source
    }

    /// Sets the .
    pub fn set(&mut self, value: Vector2D, source: FloatingOffsetSource) {
        self.value = value;
        self.source = source;
    }

    /// Clears it.
    pub fn clear(&mut self) {
        self.set(Vector2D::default(), FloatingOffsetSource::Window);
    }
}
