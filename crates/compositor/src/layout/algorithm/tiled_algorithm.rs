// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.2).

use hyperwm_utils::memory::Sp;

use crate::layout::algorithm::mode_algorithm::IModeAlgorithm;
use crate::layout::target::target::ITarget;

/// The tiled algorithm.
pub trait ITiledAlgorithm: IModeAlgorithm {
    /// The target to focus next after `old`.
    fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget>;

    /// The optional runtime layout name. Useful for generic
    /// adapter classes where the type alone cannot identify the selected
    /// layout instance.
    fn layout_name(&self) -> Option<String> {
        None
    }

    /// HyperWM: the algorithm's own order of its targets, for the overview's covers
    /// (docs/OVERVIEW.md section 13.2 item 3): scrolling's columns left to right and top to bottom within a column,
    /// monocle's cycle order; `None` (the default) for an algorithm without an order of its own (dwindle, master),
    /// whose windows the overview orders by position. The fleet Overview 2's unit overview2-glue implements it for
    /// scrolling and monocle (docs/OVERVIEW.md section 14).
    fn window_order(&self) -> Option<Vec<Sp<dyn ITarget>>> {
        None
    }
}
