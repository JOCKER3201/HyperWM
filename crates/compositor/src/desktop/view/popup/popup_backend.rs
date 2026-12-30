// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop (an interface; the popup
// holds it).
//
// The events live in `PopupBackendEvents`; implementations embed it and return it from `events()`.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Castable, Sp};
use hyperwm_utils::signal::SignalT;

use crate::protocols::core::compositor::WlSurfaceResource;

/// The events of a popup backend.
#[derive(Default)]
pub struct PopupBackendEvents {
    pub reposition: SignalT<()>,
    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub dismissed: SignalT<()>,
    pub destroy: SignalT<()>,
    pub commit: SignalT<()>,
    pub new_popup: SignalT<Sp<dyn IPopupBackend>>,
}

/// The popup backend.
pub trait IPopupBackend: Castable {
    /// The events.
    fn events(&self) -> &PopupBackendEvents;

    /// The valid.
    fn valid(&self) -> bool;
    /// The mapped.
    fn mapped(&self) -> bool;
    /// The initial commit.
    fn initial_commit(&self) -> bool;
    /// The surface.
    fn surface(&self) -> Sp<WlSurfaceResource>;
    /// The popup geometry.
    fn popup_geometry(&self) -> CBox;
    /// The surface geometry.
    fn surface_geometry(&self) -> CBox;
    /// The surface size.
    fn surface_size(&self) -> Vector2D;

    /// Applies the positioning.
    fn apply_positioning(&self, available_box: CBox, t1_coord: Vector2D);
    /// Schedules the configure.
    fn schedule_configure(&self);
}
