// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The getters return copies of the lists, so callers can call out while iterating them.
// `query()` and `hit_test()` (with a base body, never overridden) are default methods for sized implementors; `i_view_state_tracker_query_base` and `i_view_state_tracker_hit_test_base` take any tracker.

use crate::desktop::desktop_types::{LayerSurfaceSp, ViewWp, WindowSp};
use crate::desktop::state::view_hit_tester::ViewHitTester;
use crate::desktop::state::view_query::ViewQuery;

/// `IViewStateTracker::query()`'s base body.
pub fn i_view_state_tracker_query_base(this: &dyn IViewStateTracker) -> ViewQuery<'_> {
    ViewQuery::new(this)
}

/// The base body of `hit_test`.
pub fn i_view_state_tracker_hit_test_base(this: &dyn IViewStateTracker) -> ViewHitTester<'_> {
    ViewHitTester::new(this)
}

/// The view state tracker.
pub trait IViewStateTracker {
    /// The windows.
    fn windows(&self) -> Vec<WindowSp>;

    /// The layers.
    fn layers(&self) -> Vec<LayerSurfaceSp>;

    /// The other views (required).
    fn other_views(&self) -> Vec<ViewWp>;

    /// The query.
    fn query(&self) -> ViewQuery<'_>
    where
        Self: Sized,
    {
        i_view_state_tracker_query_base(self)
    }

    /// Hit tests the views.
    fn hit_test(&self) -> ViewHitTester<'_>
    where
        Self: Sized,
    {
        i_view_state_tracker_hit_test_base(self)
    }
}
