// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// The const and non-const `alpha()` overloads are one method returning `&`; the container's slots are interior-mutable (`Mut<AnimVarUp<f32>>`).

use hyperwm_utils::memory::Castable;

use crate::desktop::types::multi_animated_variable::MultiAVarContainer;

/// The alpha modifiable prop.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AlphaModifiableProp {
    #[default]
    Fade = 0,
    Last,
}

/// The alpha modifiable.
pub trait IAlphaModifiable: Castable {
    /// The alpha.
    fn alpha(&self) -> &MultiAVarContainer<f32, u8>;

    /// The alpha generic to key.
    fn alpha_generic_to_key(&self, p: AlphaModifiableProp) -> Option<u8>;

    /// Whether the alpha is not zero. Never override.
    fn alpha_non_zero(&self) -> bool {
        self.alpha().get_total() > 0.0
    }
}
