// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// `SubsurfaceOwner` is the struct embedded by the views that own subsurfaces (windows, layer surfaces, popups); `ISubsurfaceOwner` gives them its methods.

use hyperwm_utils::memory::{Castable, Mut, Sp};

use crate::desktop::view::subsurface::Subsurface;

/// The subsurface owner.
pub struct SubsurfaceOwner {
    /// The subsurface head.
    subsurface_head: Mut<Sp<Subsurface>>,
}

impl Default for SubsurfaceOwner {
    fn default() -> Self {
        SubsurfaceOwner::new()
    }
}

impl SubsurfaceOwner {
    /// Creates the subsurface owner.
    pub fn new() -> SubsurfaceOwner {
        SubsurfaceOwner {
            subsurface_head: Mut::new(Sp::null()),
        }
    }

    /// The subsurface head.
    pub fn subsurface_head(&self) -> Sp<Subsurface> {
        self.subsurface_head.get()
    }

    /// Sets the subsurface head.
    pub fn set_subsurface_head(&self, head: Sp<Subsurface>) {
        self.subsurface_head.set(head);
    }

    /// Resets the subsurface head.
    pub fn reset_subsurface_head(&self) {
        self.subsurface_head.reset();
    }

    /// The subsurface tree size.
    pub fn subsurface_tree_size(&self) -> usize {
        let head = self.subsurface_head.get();
        if head.valid() {
            head.all_children_count()
        } else {
            0
        }
    }

    /// The subsurface mapped tree size.
    pub fn subsurface_mapped_tree_size(&self) -> usize {
        let head = self.subsurface_head.get();
        if head.valid() {
            head.all_mapped_children_count()
        } else {
            0
        }
    }
}

/// The methods of `SubsurfaceOwner` on the views
/// that embed it.
pub trait ISubsurfaceOwner: Castable {
    /// The embedded subsurface owner.
    fn subsurface_owner(&self) -> &SubsurfaceOwner;

    /// The head of the subsurface tree. Never override.
    fn subsurface_head(&self) -> Sp<Subsurface> {
        self.subsurface_owner().subsurface_head()
    }

    /// The size of the subsurface tree. Never override.
    fn subsurface_tree_size(&self) -> usize {
        self.subsurface_owner().subsurface_tree_size()
    }

    /// The size of the mapped part of the subsurface tree. Never override.
    fn subsurface_mapped_tree_size(&self) -> usize {
        self.subsurface_owner().subsurface_mapped_tree_size()
    }
}
