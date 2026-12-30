// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// The parent ("this should only be a member of the layer surface, and will be init'd in the ctor") is a `Wp<LayerSurface>` handed over by the layer surface's cyclic constructor.
// `stoi` inside the error handling is `hyperwm_utils::string::stoi` (an error keeps the minimum percentage at 0).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Wp;
use hyperwm_utils::string::{VarList, stoi};

use crate::animation::controller::view_animation_controller::{
    AnimatedMovement, IViewAnimationController, ViewAnimationContext,
};
use crate::desktop::view::layer_surface::{LayerAlpha, LayerSurface};
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The percentage from layer style.
pub(crate) fn percentage_from_layer_style(style: &str) -> f32 {
    let mut min_perc = 0.0f32;

    if !style.contains('%') {
        return min_perc;
    }

    // `style.substr(style.find_last_of(' '))` throws when there is no space.
    if let Some(space) = style.rfind(' ') {
        let percstr = &style[space..];
        // The last character is dropped (a whole character here, so a non-ASCII style never splits one).
        let mut chars = percstr.chars();
        chars.next_back();
        if let Ok(v) = stoi(chars.as_str()) {
            min_perc = v as f32;
        }
        // oops
    }

    min_perc * 0.01
}

/// The forced edge from style.
pub(crate) fn forced_edge_from_style(style: &str) -> i32 {
    let args = VarList::new(style, 0, 's', false);

    if args.size() <= 1 {
        return -1;
    }

    let arg2 = args.get(1);
    if arg2 == "top" {
        return 0;
    }
    if arg2 == "bottom" {
        return 1;
    }
    if arg2 == "left" {
        return 2;
    }
    if arg2 == "right" {
        return 3;
    }

    -1
}

/// Applies the slide.
fn apply_slide(ctx: &mut ViewAnimationContext, layer: &LayerSurface, style: &str, in_: bool) {
    let geometry = layer.geometry.get();
    let middle = geometry.middle();
    let pmonitor = monitor_state().query().vec(middle).run();

    if !pmonitor.valid() {
        ctx.alpha = AnimatedMovement {
            from: if in_ { 1.0 } else { 0.0 },
            to: if in_ { 1.0 } else { 0.0 },
        };
        return;
    }

    let mpos = pmonitor.position.get();
    let msize = pmonitor.size.get();
    let edge_points: [Vector2D; 4] = [
        mpos + Vector2D::new(msize.x / 2.0, 0.0),
        mpos + Vector2D::new(msize.x / 2.0, msize.y),
        mpos + Vector2D::new(0.0, msize.y),
        mpos + Vector2D::new(msize.x, msize.y / 2.0),
    ];

    let mut closest = f32::MAX;
    let mut leader = forced_edge_from_style(style);
    if leader == -1 {
        for (i, point) in edge_points.iter().enumerate() {
            let dist = middle.distance(point) as f32;
            if dist < closest {
                leader = i as i32;
                closest = dist;
            }
        }
    }

    let pre_pos = match leader {
        0 => Vector2D::new(geometry.x, mpos.y - geometry.h),
        1 => Vector2D::new(geometry.x, mpos.y + msize.y),
        2 => Vector2D::new(mpos.x - geometry.w, geometry.y),
        3 => Vector2D::new(mpos.x + msize.x, geometry.y),
        _ => return,
    };

    if in_ {
        ctx.pos.from = pre_pos;
    } else {
        ctx.pos.to = pre_pos;
    }
}

/// Applies the popin.
fn apply_popin(ctx: &mut ViewAnimationContext, layer: &LayerSurface, style: &str, in_: bool) {
    let geometry = layer.geometry.get();
    let minperc = percentage_from_layer_style(style);
    let goalsize = (geometry.size() * minperc as f64)
        .clamp(&Vector2D::new(5.0, 5.0), &Vector2D::new(-1.0, -1.0));
    let goalpos = geometry.pos() + (geometry.size() - goalsize) / 2.0;

    ctx.alpha = AnimatedMovement {
        from: if in_ { 0.0 } else { 1.0 },
        to: if in_ { 1.0 } else { 0.0 },
    };

    if in_ {
        ctx.size.from = goalsize;
        ctx.pos.from = goalpos;
    } else {
        ctx.size.to = goalsize;
        ctx.pos.to = goalpos;
    }
}

/// The layer surface animation controller.
#[derive(Default)]
pub struct LayerSurfaceAnimationController {
    /// The parent.
    parent: Wp<LayerSurface>,
}

hyperwm_utils::impl_castable!(LayerSurfaceAnimationController: dyn IViewAnimationController);

impl LayerSurfaceAnimationController {
    /// Creates the layer surface animation controller.
    pub fn new(parent: Wp<LayerSurface>) -> LayerSurfaceAnimationController {
        LayerSurfaceAnimationController { parent }
    }

    /// The animation style: the layer rule's, else the position animation's.
    fn anim_style(parent: &LayerSurface) -> String {
        let default_style = parent.geometric.position_animation().pin().get_style();
        parent
            .rule_applicator
            .pin()
            .animation_style()
            .borrow()
            .value_or(default_style)
    }

    /// Applies it.
    pub fn apply(&self, ctx: &ViewAnimationContext) {
        let parent = self.parent.pin();
        parent
            .geometric
            .position_animation()
            .pin()
            .set_value_and_warp(ctx.pos.from);
        parent
            .geometric
            .size_animation()
            .pin()
            .set_value_and_warp(ctx.size.from);
        parent
            .alpha()
            .get(LayerAlpha::Fade as u8)
            .pin()
            .set_value_and_warp(ctx.alpha.from);

        parent.move_(ctx.pos.to);
        parent.resize(ctx.size.to);
        parent
            .alpha()
            .get(LayerAlpha::Fade as u8)
            .pin()
            .assign(ctx.alpha.to);
    }
}

impl IViewAnimationController for LayerSurfaceAnimationController {
    /// The animate in.
    fn animate_in(&self) -> ViewAnimationContext {
        let parent = self.parent.pin();
        let geometry = parent.geometry.get();
        let mut ctx = ViewAnimationContext::default();

        ctx.pos.from = geometry.pos();
        ctx.pos.to = geometry.pos();
        ctx.size.from = geometry.size();
        ctx.size.to = geometry.size();
        ctx.alpha = AnimatedMovement { from: 0.0, to: 1.0 };

        let animstyle = LayerSurfaceAnimationController::anim_style(&parent);
        if animstyle.starts_with("slide") {
            apply_slide(&mut ctx, &parent, &animstyle, true);
        } else if animstyle.starts_with("popin") {
            apply_popin(&mut ctx, &parent, &animstyle, true);
        }

        ctx
    }

    /// The animate out.
    fn animate_out(&self) -> ViewAnimationContext {
        let parent = self.parent.pin();
        let geometry = parent.geometry.get();
        let mut ctx = ViewAnimationContext::default();

        ctx.pos.from = geometry.pos();
        ctx.pos.to = geometry.pos();
        ctx.size.from = geometry.size();
        ctx.size.to = geometry.size();
        ctx.alpha = AnimatedMovement {
            from: parent.alpha().get(LayerAlpha::Fade as u8).pin().value(),
            to: 0.0,
        };

        let animstyle = LayerSurfaceAnimationController::anim_style(&parent);
        if animstyle.starts_with("slide") {
            apply_slide(&mut ctx, &parent, &animstyle, false);
        } else if animstyle.starts_with("popin") {
            apply_popin(&mut ctx, &parent, &animstyle, false);
        }

        ctx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Expected values of the animation helpers.
    #[test]
    fn percentage_from_layer_style_parses_the_last_word() {
        assert_eq!(percentage_from_layer_style("popin"), 0.0);
        assert_eq!(percentage_from_layer_style("popin 50%"), 0.5);
        // 80 * 0.01F in float arithmetic
        assert_eq!(percentage_from_layer_style("slide top 80%"), 80.0f32 * 0.01);
        // no space: `substr(npos)` throws, the catch keeps 0
        assert_eq!(percentage_from_layer_style("50%"), 0.0);
        // not a number after the space: `stoi` throws
        assert_eq!(percentage_from_layer_style("popin abc%"), 0.0);
    }

    #[test]
    fn forced_edge_from_style_reads_the_second_word() {
        assert_eq!(forced_edge_from_style("slide"), -1);
        assert_eq!(forced_edge_from_style("slide top"), 0);
        assert_eq!(forced_edge_from_style("slide bottom"), 1);
        assert_eq!(forced_edge_from_style("slide left"), 2);
        assert_eq!(forced_edge_from_style("slide right"), 3);
        assert_eq!(forced_edge_from_style("slide diagonal"), -1);
    }
}
