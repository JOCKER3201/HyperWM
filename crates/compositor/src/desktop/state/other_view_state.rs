// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `other_view_state()` returns an `Sp<OtherViewState>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5); `compositor.rs` creates it at startup.
// `views()` returns a copy of the list.

use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{ViewSp, ViewWp};
use crate::desktop::view::view::ViewType;
use crate::event::event_bus::{ViewDestroyEvent, bus};

/// The listeners of the state.
#[derive(Default)]
struct OtherViewStateListeners {
    view_create: ListenerHandle,
    view_destroy: ListenerHandle,
}

/// The other view state.
pub struct OtherViewState {
    /// The views.
    views: Mut<Vec<ViewWp>>,
    listeners: Mut<OtherViewStateListeners>,
}

impl Object for OtherViewState {}
hyperwm_utils::impl_castable!(OtherViewState);

impl OtherViewState {
    /// Creates the state.
    pub fn new(this: &Wp<OtherViewState>) -> OtherViewState {
        let s = OtherViewState {
            views: Mut::new(Vec::new()),
            listeners: Mut::new(OtherViewStateListeners::default()),
        };

        let weak = this.clone();
        let create = bus().events.view.create.listen(move |view: &ViewSp| {
            if !view.valid() || view.type_() != ViewType::LockScreen {
                return;
            }

            weak.pin().views.push(view.downgrade());
        });

        let weak = this.clone();
        let destroy = bus()
            .events
            .view
            .destroy
            .listen(move |event: &ViewDestroyEvent| {
                if event.type_ != ViewType::LockScreen {
                    return;
                }

                weak.pin()
                    .views
                    .erase_if(|view| !view.valid() || event.view == *view);
            });

        {
            let mut l = s.listeners.borrow_mut(); // leaf
            l.view_create = create;
            l.view_destroy = destroy;
        }

        s
    }

    /// The views.
    pub fn views(&self) -> Vec<ViewWp> {
        self.views.snapshot()
    }

    /// Clears it.
    pub fn clear(&self) {
        self.views.clear();
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static OTHER_VIEW_STATE: ManuallyDrop<Sp<OtherViewState>> = ManuallyDrop::new(make_shared_cyclic(OtherViewState::new));
}

/// The other view state.
pub fn other_view_state() -> Sp<OtherViewState> {
    OTHER_VIEW_STATE.with(|s| Sp::clone(s))
}
