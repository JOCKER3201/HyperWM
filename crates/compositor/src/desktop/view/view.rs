// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop: every view of the
// desktop model implements this trait from the first line on (docs/DESKTOP.md,
// section 4.1). The owner maintains it.
//
// `IView` has the supertrait `IFocusable`; the surface and the private members live in `ViewBase`, embedded by every view (docs/CONVENTIONS.md, section 6).
// `ViewBase::view_base_destructor` is the view's part of the destruction, called last by each view's `Object::destructor`.

use std::cell::Cell;

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Sp, Wp};

use crate::desktop::desktop_types::ViewWp;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::wl_surface::WlSurface;
use crate::event::event_bus::{ViewDestroyEvent, bus};
use crate::protocols::core::compositor::WlSurfaceResource;

/// The view type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ViewType {
    #[default]
    Window = 0,
    Subsurface,
    Popup,
    LayerSurface,
    LockScreen,
}

/// The data members of `IView` (the surface, the self reference,
/// the type, the address and whether the view is initialized).
pub struct ViewBase {
    /// The wl surface.
    pub(crate) wl_surface: Sp<WlSurface>,
    /// The self.
    self_: Mut<ViewWp>,
    /// The type.
    type_: Cell<ViewType>,
    /// The address.
    address: Cell<usize>,
    /// The initialized.
    initialized: Cell<bool>,
}

impl ViewBase {
    /// Creates the view base.
    pub fn new(wl_surface: Sp<WlSurface>) -> ViewBase {
        ViewBase {
            wl_surface,
            self_: Mut::new(Wp::default()),
            type_: Cell::new(ViewType::Window),
            address: Cell::new(0),
            initialized: Cell::new(false),
        }
    }

    /// Called by each view once it is shared (its `create`).
    pub fn init_view(&self, self_: ViewWp, type_: ViewType) {
        let view = self_.lock();

        if !view.valid() {
            return;
        }

        self.self_.set(self_);
        self.type_.set(type_);
        self.address.set(view.addr());
        self.initialized.set(true);

        bus().events.view.create.emit(view);
    }

    /// Emits `view.destroy` for an initialized view.
    pub fn view_base_destructor(&self) {
        if !self.initialized.get() {
            return;
        }

        bus().events.view.destroy.emit(ViewDestroyEvent {
            view: self.self_.get(),
            type_: self.type_.get(),
        });
    }

    /// The view's address for logs and IPC.
    pub fn address(&self) -> usize {
        self.address.get()
    }
}

/// The base body of `wl_surface`.
pub fn i_view_wl_surface_base(this: &(impl IView + ?Sized)) -> Sp<WlSurface> {
    this.view_base().wl_surface.clone()
}

/// `IView::resource()`'s base body.
pub fn i_view_resource_base(this: &(impl IView + ?Sized)) -> Sp<WlSurfaceResource> {
    let wl_surface = &this.view_base().wl_surface;
    if wl_surface.valid() {
        wl_surface.resource()
    } else {
        Sp::null()
    }
}

/// The view.
pub trait IView: IFocusable {
    /// The embedded data members of `IView`.
    fn view_base(&self) -> &ViewBase;

    /// The wl surface.
    fn wl_surface(&self) -> Sp<WlSurface> {
        i_view_wl_surface_base(self)
    }

    /// The resource.
    fn resource(&self) -> Sp<WlSurfaceResource> {
        i_view_resource_base(self)
    }

    /// The type .
    fn type_(&self) -> ViewType;

    /// The mapped.
    fn mapped(&self) -> bool;

    /// The desktop component.
    fn desktop_component(&self) -> bool;

    /// The logical box.
    fn logical_box(&self) -> Option<CBox>;

    /// The surface logical box.
    fn surface_logical_box(&self) -> Option<CBox>;

    /// The cant lock cursor.
    fn cant_lock_cursor(&self) -> bool;
}
