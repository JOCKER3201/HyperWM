// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The parent is a `Wp<Window>` to the window whose presentation holds this controller, valid from the end of the window's construction on.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Wp};
use hyperwm_utils::string::stoi::stoi;
use hyperwm_utils::string::var_list::VarList;

use crate::animation::controller::view_animation_controller::{
    IViewAnimationController, ViewAnimationContext,
};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::desktop::view::window::window::{Window, WindowAlpha};

/// The percentage from style.
fn percentage_from_style(style: &str, ignore_leading_percentage: bool) -> f32 {
    let mut min_perc: f32 = 0.0;

    if ignore_leading_percentage && style.starts_with('%') {
        return min_perc;
    }

    if !style.contains('%') {
        return min_perc;
    }

    // `style.substr(style.find_last_of(' '))` throws for a style without a
    // space; the catch keeps the minimum at 0.
    if let Some(space) = style.rfind(' ') {
        let percstr = &style[space..];
        let end = percstr.len() - 1;
        if let Ok(v) = stoi(percstr.get(..end).unwrap_or("")) {
            min_perc = v as f32;
        }
    }

    min_perc / 100.0
}

/// Applies the popin.
fn apply_popin(ctx: &mut ViewAnimationContext, close: bool, min_perc: f32) {
    let goalpos = ctx.pos.to;
    let goalsize = ctx.size.to;
    let endsize = (goalsize * f64::from(min_perc)).clamp(
        &Vector2D::new(5.0, 5.0),
        &Vector2D::new(goalsize.x, goalsize.y),
    );
    let endpos = goalpos + goalsize / 2.0 - endsize / 2.0;

    if !close {
        ctx.size.from = endsize;
        ctx.pos.from = endpos;
    } else {
        ctx.size.to = endsize;
        ctx.pos.to = endpos;
    }
}

/// Applies the gnomed.
fn apply_gnomed(ctx: &mut ViewAnimationContext, close: bool) {
    let goalpos = ctx.pos.to;
    let goalsize = ctx.size.to;
    let gnomepos = goalpos + Vector2D::new(0.0, goalsize.y / 2.0);
    let gnomesz = Vector2D::new(goalsize.x, 0.0);

    if close {
        ctx.pos.to = gnomepos;
        ctx.size.to = gnomesz;
    } else {
        ctx.pos.from = gnomepos;
        ctx.size.from = gnomesz;
    }
}

/// Applies the slide.
fn apply_slide(ctx: &mut ViewAnimationContext, window: &Window, force: &str, close: bool) {
    let goalpos = ctx.pos.to;
    let goalsize = ctx.size.to;
    let pmonitor = window.monitor.get().lock();

    ctx.size.from = goalsize;
    ctx.size.to = goalsize;

    if !pmonitor.valid() {
        return;
    }

    let pos_offset;

    if !force.is_empty() {
        if force == "bottom" {
            pos_offset =
                Vector2D::new(goalpos.x, pmonitor.position.get().y + pmonitor.size.get().y);
        } else if force == "left" {
            pos_offset = goalpos - Vector2D::new(goalsize.x, 0.0);
        } else if force == "right" {
            pos_offset = goalpos + Vector2D::new(goalsize.x, 0.0);
        } else {
            pos_offset = Vector2D::new(goalpos.x, pmonitor.position.get().y - goalsize.y);
        }

        if !close {
            ctx.pos.from = pos_offset;
        } else {
            ctx.pos.to = pos_offset;
        }

        return;
    }

    let midpoint = goalpos + goalsize / 2.0;
    let monbox = pmonitor.logical_box();

    let distances: [f32; 4] = [
        (midpoint.y - monbox.y) as f32,
        (monbox.x + monbox.w - midpoint.x) as f32,
        (monbox.y + monbox.h - midpoint.y) as f32,
        (midpoint.x - monbox.x) as f32,
    ];

    // the first smallest value.
    let mut min_dist = distances[0];
    for d in &distances[1..] {
        if *d < min_dist {
            min_dist = *d;
        }
    }

    if min_dist == distances[2] {
        pos_offset = Vector2D::new(goalpos.x, pmonitor.position.get().y + pmonitor.size.get().y);
    } else if min_dist == distances[3] {
        pos_offset = goalpos - Vector2D::new(goalsize.x, 0.0);
    } else if min_dist == distances[1] {
        pos_offset = goalpos + Vector2D::new(goalsize.x, 0.0);
    } else {
        pos_offset = Vector2D::new(goalpos.x, pmonitor.position.get().y - goalsize.y);
    }

    if !close {
        ctx.pos.from = pos_offset;
    } else {
        ctx.pos.to = pos_offset;
    }
}

/// Applies the window style.
fn apply_window_style(ctx: &mut ViewAnimationContext, window: &Window, close: bool) {
    let anim_style = window
        .geometric
        .position_animation()
        .pin()
        .get_style()
        .to_ascii_lowercase();

    let anim_list = VarList::new(&anim_style, 0, 's', false);

    if window
        .rule_applicator
        .animation_style()
        .borrow()
        .has_value()
    {
        let style = window.rule_applicator.animation_style().borrow().value();

        if style.starts_with("slide") {
            let anim_list2 = VarList::new(&style, 0, 's', false);
            apply_slide(ctx, window, &anim_list2.get(1), close);
        } else if style == "gnomed" || style == "gnome" {
            apply_gnomed(ctx, close);
        } else {
            apply_popin(ctx, close, percentage_from_style(&style, false));
        }

        return;
    }

    if anim_list.get(0) == "slide" {
        apply_slide(ctx, window, &anim_list.get(1), close);
    } else if anim_list.get(0) == "gnomed" || anim_list.get(0) == "gnome" {
        apply_gnomed(ctx, close);
    } else {
        apply_popin(ctx, close, percentage_from_style(&anim_style, true));
    }
}

/// The window animation controller.
pub struct WindowAnimationController {
    /// The parent.
    parent: Wp<Window>,
}

impl Object for WindowAnimationController {}
hyperwm_utils::impl_castable!(WindowAnimationController: dyn IViewAnimationController);

impl WindowAnimationController {
    /// Creates the window animation controller.
    pub fn new(parent: Wp<Window>) -> WindowAnimationController {
        WindowAnimationController { parent }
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
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .set_value_and_warp(ctx.alpha.from);

        parent.move_(ctx.pos.to);
        parent.resize(ctx.size.to);
        parent
            .presentation()
            .alpha(WindowAlpha::Fade)
            .pin()
            .assign(ctx.alpha.to);
    }
}

impl IViewAnimationController for WindowAnimationController {
    /// The animate in.
    fn animate_in(&self) -> ViewAnimationContext {
        let parent = self.parent.pin();
        let mut ctx = ViewAnimationContext::default();

        ctx.pos.from = parent.position(GeometricValueType::Goal);
        ctx.pos.to = parent.position(GeometricValueType::Goal);
        ctx.size.from = parent.size(GeometricValueType::Goal);
        ctx.size.to = parent.size(GeometricValueType::Goal);
        ctx.alpha.from = 0.0;
        ctx.alpha.to = 1.0;

        // Do not apply movement anims to X11 ORs
        if !parent.backend().traits().suggests_no_border {
            apply_window_style(&mut ctx, &parent, false);
        }

        ctx
    }

    /// The animate out.
    fn animate_out(&self) -> ViewAnimationContext {
        let parent = self.parent.pin();
        let mut ctx = ViewAnimationContext::default();

        ctx.pos.from = parent.position(GeometricValueType::Current);
        ctx.pos.to = parent.position(GeometricValueType::Goal);
        ctx.size.from = parent.size(GeometricValueType::Current);
        ctx.size.to = parent.size(GeometricValueType::Goal);

        ctx.alpha.from = parent.presentation().alpha(WindowAlpha::Fade).pin().value();
        ctx.alpha.to = 0.0;

        // Do not apply movement anims to X11 ORs
        if !parent.backend().traits().suggests_no_border {
            apply_window_style(&mut ctx, &parent, true);
        }

        ctx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentage_from_style_reads_the_trailing_percentage() {
        assert_eq!(percentage_from_style("popin 80%", false), 0.8);
        assert_eq!(percentage_from_style("popin", false), 0.0);
        // No space before the percentage: the style is not parsed.
        assert_eq!(percentage_from_style("80%", false), 0.0);
        assert_eq!(percentage_from_style("%popin 50%", true), 0.0);
        assert_eq!(percentage_from_style("popin 50%", true), 0.5);
        assert_eq!(percentage_from_style("popin x%", false), 0.0);
    }

    #[test]
    fn popin_shrinks_around_the_middle() {
        let mut ctx = ViewAnimationContext::default();
        ctx.pos.to = Vector2D::new(100.0, 100.0);
        ctx.size.to = Vector2D::new(200.0, 100.0);
        apply_popin(&mut ctx, false, 0.5);
        assert_eq!(ctx.size.from, Vector2D::new(100.0, 50.0));
        assert_eq!(ctx.pos.from, Vector2D::new(150.0, 125.0));

        let mut ctx = ViewAnimationContext::default();
        ctx.pos.to = Vector2D::new(0.0, 0.0);
        ctx.size.to = Vector2D::new(200.0, 100.0);
        apply_popin(&mut ctx, true, 0.0);
        // clamped to at least 5x5
        assert_eq!(ctx.size.to, Vector2D::new(5.0, 5.0));
        assert_eq!(ctx.pos.to, Vector2D::new(97.5, 47.5));
    }

    #[test]
    fn gnomed_collapses_to_the_horizontal_middle_line() {
        let mut ctx = ViewAnimationContext::default();
        ctx.pos.to = Vector2D::new(10.0, 20.0);
        ctx.size.to = Vector2D::new(300.0, 200.0);
        apply_gnomed(&mut ctx, false);
        assert_eq!(ctx.pos.from, Vector2D::new(10.0, 120.0));
        assert_eq!(ctx.size.from, Vector2D::new(300.0, 0.0));

        let mut ctx = ViewAnimationContext::default();
        ctx.pos.to = Vector2D::new(10.0, 20.0);
        ctx.size.to = Vector2D::new(300.0, 200.0);
        apply_gnomed(&mut ctx, true);
        assert_eq!(ctx.pos.to, Vector2D::new(10.0, 120.0));
        assert_eq!(ctx.size.to, Vector2D::new(300.0, 0.0));
    }
}
