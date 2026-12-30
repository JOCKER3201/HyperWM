// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `layer_state()` returns an `Sp<LayerState>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5); `compositor.rs` creates it at startup.
// `layers()` returns a copy of the list; `remove_safe` takes the layer by reference.

use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{LayerSurfaceSp, ViewSp};
use crate::desktop::view::layer_surface::LayerSurface;
use crate::event::event_bus::bus;

/// The listeners of the layer state.
#[derive(Default)]
struct LayerStateListeners {
    view_create: ListenerHandle,
}

/// The layer state.
pub struct LayerState {
    /// The layers.
    layers: Mut<Vec<LayerSurfaceSp>>,
    listeners: Mut<LayerStateListeners>,
}

impl Object for LayerState {}
hyperwm_utils::impl_castable!(LayerState);

impl LayerState {
    /// Creates the state.
    pub fn new(this: &Wp<LayerState>) -> LayerState {
        let s = LayerState {
            layers: Mut::new(Vec::new()),
            listeners: Mut::new(LayerStateListeners::default()),
        };

        let weak = this.clone();
        let l = bus().events.view.create.listen(move |view: &ViewSp| {
            let layer = LayerSurface::from_view(view.clone());
            if !layer.valid() {
                return;
            }

            weak.pin().layers.push(layer);
        });
        s.listeners.borrow_mut().view_create = l;

        s
    }

    /// The layers.
    pub fn layers(&self) -> Vec<LayerSurfaceSp> {
        self.layers.snapshot()
    }

    /// Removes a layer surface safely.
    pub fn remove_safe(&self, ls: &LayerSurfaceSp) {
        self.layers.erase_if(|el| !el.valid() || el == ls);
    }

    /// Clears it.
    pub fn clear(&self) {
        self.layers.clear();
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static LAYER_STATE: ManuallyDrop<Sp<LayerState>> = ManuallyDrop::new(make_shared_cyclic(LayerState::new));
}

/// The layer state.
pub fn layer_state() -> Sp<LayerState> {
    LAYER_STATE.with(|s| Sp::clone(s))
}
