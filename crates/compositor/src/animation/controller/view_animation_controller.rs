// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime.
//
// `IViewAnimationController` is a trait with `Castable` as supertrait (docs/CONVENTIONS.md, section 6); its methods are `animate_in`/`animate_out`.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Castable;

/// An animated movement of a value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AnimatedMovement<T> {
    pub from: T,
    pub to: T,
}

/// The context of a view animation.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ViewAnimationContext {
    pub pos: AnimatedMovement<Vector2D>,
    pub size: AnimatedMovement<Vector2D>,
    pub alpha: AnimatedMovement<f32>,
}

/// The view animation controller.
pub trait IViewAnimationController: Castable {
    /// The animate in.
    fn animate_in(&self) -> ViewAnimationContext;

    /// The animate out.
    fn animate_out(&self) -> ViewAnimationContext;
}
