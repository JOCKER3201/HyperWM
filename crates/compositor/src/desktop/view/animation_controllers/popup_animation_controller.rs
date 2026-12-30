// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// The parent ("this should only be a member of the popup, and will be init'd in the ctor") is a `Wp<Popup>` handed over by the popup's cyclic constructor.

use hyperwm_utils::memory::Wp;

use crate::animation::controller::view_animation_controller::{
    AnimatedMovement, IViewAnimationController, ViewAnimationContext,
};
use crate::desktop::view::popup::{Popup, PopupAlpha};
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;

/// The popup animation controller.
#[derive(Default)]
pub struct PopupAnimationController {
    /// The parent.
    parent: Wp<Popup>,
}

hyperwm_utils::impl_castable!(PopupAnimationController: dyn IViewAnimationController);

impl PopupAnimationController {
    /// Creates the popup animation controller.
    pub fn new(parent: Wp<Popup>) -> PopupAnimationController {
        PopupAnimationController { parent }
    }

    /// Applies it.
    pub fn apply(&self, ctx: &ViewAnimationContext) {
        if ctx.alpha.from != ctx.alpha.to {
            let parent = self.parent.pin();
            let fade = parent.alpha().get(PopupAlpha::Fade as u8);
            fade.pin().set_value_and_warp(ctx.alpha.from);
            fade.pin().assign(ctx.alpha.to);
        }
    }
}

impl IViewAnimationController for PopupAnimationController {
    /// The animate in.
    fn animate_in(&self) -> ViewAnimationContext {
        let parent = self.parent.pin();
        let mut ctx = ViewAnimationContext::default();

        ctx.pos.from = parent.coords_global();
        ctx.pos.to = parent.coords_global();
        ctx.size.from = parent.popup_size();
        ctx.size.to = parent.popup_size();
        ctx.alpha = AnimatedMovement { from: 0.0, to: 1.0 };

        ctx
    }

    /// The animate out.
    fn animate_out(&self) -> ViewAnimationContext {
        let parent = self.parent.pin();
        let mut ctx = ViewAnimationContext::default();

        ctx.pos.from = parent.coords_global();
        ctx.pos.to = parent.coords_global();
        ctx.size.from = parent.popup_size();
        ctx.size.to = parent.popup_size();
        ctx.alpha = AnimatedMovement {
            from: parent.alpha().get(PopupAlpha::Fade as u8).pin().value(),
            to: 0.0,
        };

        ctx
    }
}
