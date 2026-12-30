// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The interface every layout algorithm implements (dwindle, master, monocle
// of layout-core-tiled; scrolling and the default floating algorithm of
// layout-scrolling-floating).
//
// The parent algorithm and the default fullscreen handler live in `ModeAlgorithmBase`, embedded by every algorithm; its constructor creates the default handler with a null algorithm, which `ModeAlgorithmBase::init` sets once the algorithm is held: the handler refers back through a `Wp`. Each algorithm's `create()` calls it right after `make_unique`.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Castable, Mut, Sp, Up, Wp, make_unique};
use hyperwm_utils::upcast;

use crate::config::shared::config_errors::ErrorResult;
use crate::helpers::math::direction::Direction;
use crate::layout::algorithm::algorithm::Algorithm;
use crate::layout::layout_manager::RectCorner;
use crate::layout::space::space::RecalculateReason;
use crate::layout::target::target::ITarget;
use crate::managers::fullscreen::handler::fullscreen_handler::{
    DefaultFullscreenHandler, IFullscreenHandler,
};

/// The protected data members of `IModeAlgorithm`.
pub struct ModeAlgorithmBase {
    /// The parent algorithm.
    pub parent: Mut<Wp<Algorithm>>,
    /// The default fullscreen handler: layouts that wish to implement custom FS
    /// handlers must overwrite this in their constructors.
    pub default_fullscreen_handler: Mut<Up<dyn IFullscreenHandler>>,
}

impl Default for ModeAlgorithmBase {
    fn default() -> Self {
        ModeAlgorithmBase::new()
    }
}

impl ModeAlgorithmBase {
    /// Creates the base with the default fullscreen handler.
    pub fn new() -> ModeAlgorithmBase {
        // The handler's algorithm is set by `init` once the algorithm is held.
        let handler = make_unique(DefaultFullscreenHandler::new(Wp::null()));
        ModeAlgorithmBase {
            parent: Mut::new(Wp::null()),
            default_fullscreen_handler: Mut::new(upcast!(handler, dyn IFullscreenHandler)),
        }
    }

    /// Points the default
    /// handler at the algorithm, once it is held (see the file header).
    pub fn init(&self, this: Wp<dyn IModeAlgorithm>) {
        self.default_fullscreen_handler
            .pin()
            .fullscreen_handler_base()
            .algorithm
            .set(this);
    }
}

/// The base body of `layout_msg`.
pub fn i_mode_algorithm_layout_msg_base(
    _this: &(impl IModeAlgorithm + ?Sized),
    _sv: &str,
) -> ErrorResult {
    Ok(())
}

/// The base body of `predict_size_for_new_target`.
pub fn i_mode_algorithm_predict_size_for_new_target_base(
    _this: &(impl IModeAlgorithm + ?Sized),
) -> Option<Vector2D> {
    None
}

/// The base body of `get_fs_handler`.
pub fn i_mode_algorithm_get_fs_handler_base(
    this: &(impl IModeAlgorithm + ?Sized),
) -> Wp<dyn IFullscreenHandler> {
    this.mode_algorithm_base()
        .default_fullscreen_handler
        .downgrade()
}

/// The base body of `focal_point_for_dir`.
pub fn i_mode_algorithm_focal_point_for_dir_base(
    this: &(impl IModeAlgorithm + ?Sized),
    t: Sp<dyn ITarget>,
    dir: Direction,
) -> Option<Vector2D> {
    let base = this.mode_algorithm_base();

    let get_fullscreen_bb = || -> Option<CBox> {
        let parent = base.parent.lock();
        if !parent.valid() {
            return None;
        }
        let space = parent.space();
        if !space.valid() {
            return None;
        }
        let ws = space.workspace();
        if !ws.valid() || !ws.monitor.valid() {
            return None;
        }
        Some(ws.monitor.pin().logical_box())
    };

    let windowidealbb =
        if base
            .default_fullscreen_handler
            .pin()
            .is_fullscreen(t.clone(), None, Some(true))
        {
            get_fullscreen_bb()
                .unwrap_or_else(|| t.window().get_window_ideal_bounding_box_ignore_reserved())
        } else {
            t.window().get_window_ideal_bounding_box_ignore_reserved()
        };

    let focal_point = match dir {
        Direction::Up => windowidealbb.pos() + Vector2D::new(windowidealbb.size().x / 2.0, -1.0),
        Direction::Down => {
            windowidealbb.pos()
                + Vector2D::new(windowidealbb.size().x / 2.0, windowidealbb.size().y + 1.0)
        }
        Direction::Left => windowidealbb.pos() + Vector2D::new(-1.0, windowidealbb.size().y / 2.0),
        Direction::Right => {
            windowidealbb.pos()
                + Vector2D::new(windowidealbb.size().x + 1.0, windowidealbb.size().y / 2.0)
        }
        _ => return None,
    };

    Some(focal_point)
}

/// The mode algorithm.
pub trait IModeAlgorithm: Castable {
    /// The embedded data members.
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase;

    /// A completely new target.
    fn new_target(&self, target: Sp<dyn ITarget>);

    /// A target moved into the algorithm
    /// (from another).
    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>);

    /// A target removed.
    fn remove_target(&self, target: Sp<dyn ITarget>);

    /// A target is being resized by a
    /// delta. Corner none likely means not interactive.
    fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner);

    /// Recalculate the layout.
    fn recalculate(&self, reason: RecalculateReason);

    /// Swaps two targets.
    fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>);

    /// Move a target in a given
    /// direction.
    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool);

    /// Handle layout messages (optional).
    fn layout_msg(&self, sv: &str) -> ErrorResult {
        i_mode_algorithm_layout_msg_base(self, sv)
    }

    /// Predict the size of a new window (optional).
    fn predict_size_for_new_target(&self) -> Option<Vector2D> {
        i_mode_algorithm_predict_size_for_new_target_base(self)
    }

    /// Expose an algorithm-owned FS handler (optional).
    /// Each algorithm that wishes to implement its own FS handler must
    /// override this method to return its FS handler. The FS handler is owned by
    /// the owning layout so there are no concerns of ownership.
    fn get_fs_handler(&self) -> Wp<dyn IFullscreenHandler> {
        i_mode_algorithm_get_fs_handler_base(self)
    }

    /// The focal point for a direction; implemented here.
    fn focal_point_for_dir(&self, t: Sp<dyn ITarget>, dir: Direction) -> Option<Vector2D> {
        i_mode_algorithm_focal_point_for_dir_base(self, t, dir)
    }
}
