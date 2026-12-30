// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (docs/DESKTOP.md,
// section 4.1).
//
// `PopupOwner` is the struct embedded by the views that own popups (windows, layer surfaces); `IPopupOwner` gives them its methods.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Sp};

use crate::desktop::view::popup::Popup;
use crate::desktop::view::view::IView;

/// The popup owner.
pub struct PopupOwner {
    /// The popup head.
    popup_head: Mut<Sp<Popup>>,
}

impl Default for PopupOwner {
    fn default() -> Self {
        PopupOwner::new()
    }
}

impl PopupOwner {
    /// Creates the popup owner.
    pub fn new() -> PopupOwner {
        PopupOwner {
            popup_head: Mut::new(Sp::null()),
        }
    }

    /// The popup head.
    pub fn popup_head(&self) -> Sp<Popup> {
        self.popup_head.get()
    }

    /// Sets the popup head.
    pub fn set_popup_head(&self, head: Sp<Popup>) {
        self.popup_head.set(head);
    }

    /// Resets the popup head.
    pub fn reset_popup_head(&self) {
        self.popup_head.reset();
    }

    /// The popup tree size.
    pub fn popup_tree_size(&self) -> usize {
        let head = self.popup_head.get();
        if head.valid() {
            head.all_children_count()
        } else {
            0
        }
    }

    /// The popup mapped tree size.
    pub fn popup_mapped_tree_size(&self) -> usize {
        let head = self.popup_head.get();
        if head.valid() {
            head.all_mapped_children_count()
        } else {
            0
        }
    }

    /// Whether it has popup at.
    pub fn has_popup_at(&self, vec: Vector2D) -> bool {
        if self.popup_mapped_tree_size() == 0 {
            return false;
        }

        let popup = self.popup_head().at(vec, false);

        popup.valid() && popup.wl_surface().valid() && popup.wl_surface().resource().valid()
    }
}

/// The methods of `PopupOwner` on the views that
/// embed it.
pub trait IPopupOwner: Castable {
    /// The embedded popup owner.
    fn popup_owner(&self) -> &PopupOwner;

    /// The head of the popup tree. Never override.
    fn popup_head(&self) -> Sp<Popup> {
        self.popup_owner().popup_head()
    }

    /// The size of the popup tree. Never override.
    fn popup_tree_size(&self) -> usize {
        self.popup_owner().popup_tree_size()
    }

    /// The size of the mapped part of the popup tree. Never override.
    fn popup_mapped_tree_size(&self) -> usize {
        self.popup_owner().popup_mapped_tree_size()
    }

    /// Whether there is a popup at the position. Never override.
    fn has_popup_at(&self, vec: Vector2D) -> bool {
        self.popup_owner().has_popup_at(vec)
    }
}
