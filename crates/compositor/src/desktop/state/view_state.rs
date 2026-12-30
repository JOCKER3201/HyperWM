// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `view_state()` returns an `Sp<ViewState>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5).
// `query()` and `hit_test()` are also inherent methods, so callers need not import `IViewStateTracker`.

use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Object, Sp, make_shared};

use crate::desktop::desktop_types::{LayerSurfaceSp, ViewWp, WindowSp};
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::state::other_view_state::other_view_state;
use crate::desktop::state::view_hit_tester::ViewHitTester;
use crate::desktop::state::view_query::ViewQuery;
use crate::desktop::state::view_state_tracker::{
    IViewStateTracker, i_view_state_tracker_hit_test_base, i_view_state_tracker_query_base,
};
use crate::desktop::state::window_state::window_state;

/// The view state.
#[derive(Default)]
pub struct ViewState {}

impl Object for ViewState {}
hyperwm_utils::impl_castable!(ViewState);

impl IViewStateTracker for ViewState {
    /// The windows.
    fn windows(&self) -> Vec<WindowSp> {
        window_state().windows()
    }

    /// The layers.
    fn layers(&self) -> Vec<LayerSurfaceSp> {
        layer_state().layers()
    }

    /// The other views.
    fn other_views(&self) -> Vec<ViewWp> {
        other_view_state().views()
    }
}

impl ViewState {
    /// `query` (`IViewStateTracker::query`).
    pub fn query(&self) -> ViewQuery<'_> {
        i_view_state_tracker_query_base(self)
    }

    /// Hit tests the views.
    pub fn hit_test(&self) -> ViewHitTester<'_> {
        i_view_state_tracker_hit_test_base(self)
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static STATE: ManuallyDrop<Sp<ViewState>> = ManuallyDrop::new(make_shared(ViewState::default()));
}

/// The view state.
pub fn view_state() -> Sp<ViewState> {
    STATE.with(|s| Sp::clone(s))
}
