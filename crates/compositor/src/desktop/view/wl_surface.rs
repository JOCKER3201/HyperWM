// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// `assign` and `assign_with_owner` assign a surface (and an owner); `assign_resource` assigns a resource; `exists` tells whether there is a surface; comparisons compare `resource()` at the call sites.
// The type is neither `Clone` nor movable out of its `Sp`.

use hyperwm_protocols::{wayland, wlr_layer_shell_unstable_v1 as layer_shell};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::desktop::desktop_types::{ViewSp, ViewWp};
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::layer_surface::LayerSurface;
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::{IView, ViewType};
use crate::desktop::view::window::window::Window;
use crate::helpers::math::math::transform_from_wl;
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::fractional_scale::PROTO_FRACTIONAL;
use crate::protocols::pointer_constraints::PointerConstraint;
use crate::rassert;

/// The events of the surface.
#[derive(Default)]
pub struct WlSurfaceEvents {
    /// `destroy`.
    pub destroy: SignalT<()>,
}

/// The listeners of the surface.
#[derive(Default)]
pub struct WlSurfaceListeners {
    /// `destroy`.
    pub destroy: ListenerHandle,
}

/// The desktop's view of a `wl_surface` (not the protocol object, which is `crate::protocols::core::compositor::WlSurfaceResource`).
pub struct WlSurface {
    /// Allow stretching. Useful for plugins.
    pub fill_ignore_small: Mut<bool>,
    /// Used by the alpha-modifier protocol.
    pub alpha_modifier: Mut<f32>,
    /// Used by the hyperwm-surface protocol.
    pub overall_opacity: Mut<f32>,
    /// The visible region.
    pub visible_region: Mut<Region>,
    /// Used by the ext-background-effect protocol.
    pub has_background_effect: Mut<bool>,
    /// The blur region.
    pub blur_region: Mut<Region>,
    /// The events.
    pub events: WlSurfaceEvents,
    /// The self.
    pub self_: Mut<Wp<WlSurface>>,
    /// The inert.
    inert: Mut<bool>,
    /// The resource.
    resource: Mut<Wp<WlSurfaceResource>>,
    /// The view.
    view: Mut<ViewWp>,
    /// The constraint.
    constraint: Mut<Wp<PointerConstraint>>,
    /// The listeners.
    listeners: Mut<WlSurfaceListeners>,
}

impl Object for WlSurface {
    /// Cleans up when it is dropped.
    fn destructor(&self) {
        self.destroy();
    }
}
hyperwm_utils::impl_castable!(WlSurface);

impl WlSurface {
    /// Creates the wl surface.
    fn new() -> WlSurface {
        WlSurface {
            fill_ignore_small: Mut::new(false),
            alpha_modifier: Mut::new(1.0),
            overall_opacity: Mut::new(1.0),
            visible_region: Mut::new(Region::default()),
            has_background_effect: Mut::new(false),
            blur_region: Mut::new(Region::default()),
            events: WlSurfaceEvents::default(),
            self_: Mut::new(Wp::default()),
            inert: Mut::new(true),
            resource: Mut::new(Wp::default()),
            view: Mut::new(Wp::default()),
            constraint: Mut::new(Wp::default()),
            listeners: Mut::new(WlSurfaceListeners::default()),
        }
    }

    /// Creates the wl surface.
    pub fn create() -> Sp<WlSurface> {
        let p = make_shared(WlSurface::new());
        p.self_.set(p.downgrade());
        p
    }

    /// Anonymous surfaces are non-desktop components, e.g. a cursor surface or a DnD.
    pub fn assign(&self, surface: Sp<WlSurfaceResource>) {
        self.resource.set(surface.downgrade());
        self.init();
        self.inert.set(false);
    }

    /// The assign with owner.
    pub fn assign_with_owner(&self, surface: Sp<WlSurfaceResource>, owner: ViewSp) {
        self.view.set(owner.downgrade());
        self.resource.set(surface.downgrade());
        self.init();
        self.inert.set(false);
    }

    /// The unassign.
    pub fn unassign(&self) {
        self.destroy();
    }

    /// Assigns a surface resource.
    pub fn assign_resource(&self, surface: Sp<WlSurfaceResource>) {
        self.destroy();
        self.resource.set(surface.downgrade());
        self.init();
    }

    /// The resource.
    pub fn resource(&self) -> Sp<WlSurfaceResource> {
        self.resource.lock()
    }

    /// Whether there is a surface.
    pub fn exists(&self) -> bool {
        self.resource.valid()
    }

    /// Means surface is smaller than the requested size.
    pub fn small(&self) -> bool {
        let view = self.view.lock();
        if !view.valid() || view.type_() != ViewType::Window || !self.exists() {
            return false;
        }

        if !self.resource.pin().current.borrow().texture.valid() {
            return false;
        }

        let o = dynamic_pointer_cast::<Window, _>(&view);
        if !o.valid()
            || !IView::mapped(&*o)
            || !IFocusable::accepts_input(&*o)
            || !IAlphaModifiable::alpha_non_zero(&*o)
        {
            return false;
        }

        let reported_size = o.backend().reported_size();
        let current_size = self.resource.pin().current.borrow().size;

        reported_size.x > current_size.x + 1.0 || reported_size.y > current_size.y + 1.0
    }

    /// Returns a corrective vector for small() surfaces.
    pub fn correct_small_vec(&self) -> Vector2D {
        let view = self.view.lock();
        if !view.valid()
            || view.type_() != ViewType::Window
            || !self.exists()
            || !self.small()
            || !self.fill_ignore_small.get()
        {
            return Vector2D::default();
        }

        let size = self.get_viewporter_corrected_size();
        let o = dynamic_pointer_cast::<Window, _>(&view);
        let rep = o.backend().reported_size();

        Vector2D::new((rep.x - size.x) / 2.0, (rep.y - size.y) / 2.0).clamp(
            &Vector2D::default(),
            &Vector2D::new(f64::INFINITY, f64::INFINITY),
        ) * (o.size(GeometricValueType::Current) / rep)
    }

    /// Returns a corrective vector for small() surfaces, in BL coords.
    pub fn correct_small_vec_buf(&self) -> Vector2D {
        if !self.exists()
            || !self.small()
            || self.fill_ignore_small.get()
            || !self.resource.pin().current.borrow().texture.valid()
        {
            return Vector2D::default();
        }

        let size = self.get_viewporter_corrected_size();
        let bs = self.resource.pin().current.borrow().buffer_size;

        Vector2D::new((bs.x - size.x) / 2.0, (bs.y - size.y) / 2.0).clamp(
            &Vector2D::default(),
            &Vector2D::new(f64::INFINITY, f64::INFINITY),
        )
    }

    /// The viewporter corrected size.
    pub fn get_viewporter_corrected_size(&self) -> Vector2D {
        if !self.exists() || !self.resource.pin().current.borrow().texture.valid() {
            return Vector2D::default();
        }

        let resource = self.resource.pin();
        let current = resource.current.borrow();
        if current.viewport.has_destination {
            current.viewport.destination
        } else {
            current.buffer_size
        }
    }

    /// Logical coordinates. May be wrong if the surface is unassigned.
    pub fn compute_damage(&self, box_: Option<CBox>) -> Region {
        let resource = self.resource.pin();

        if !resource.current.borrow().texture.valid() {
            return Region::default();
        }

        let bufsize = resource.current.borrow().buffer_size;
        if bufsize.x <= 0.0 || bufsize.y <= 0.0 {
            return Region::default();
        }

        let scaledsrcsize = {
            let current = resource.current.borrow();
            if current.viewport.has_source {
                current.viewport.source.size() * current.scale as f64
            } else {
                current.buffer_size
            }
        };
        if scaledsrcsize.x <= 0.0 || scaledsrcsize.y <= 0.0 {
            return Region::default();
        }

        let surfsize = resource.current.borrow().size;
        if surfsize.x <= 0.0 || surfsize.y <= 0.0 {
            return Region::default();
        }

        let mut box_size: Option<Vector2D> = None;
        if let Some(b) = box_ {
            box_size = Some(b.size());

            let view = self.view.lock();
            if view.type_() == ViewType::Window {
                let window = dynamic_pointer_cast::<Window, _>(&view);
                if !window.valid() {
                    return Region::default();
                }

                box_size = Some(window.backend().surface_local_to_buffer(box_size.unwrap()));
            }

            let bs = box_size.unwrap();
            if bs.x <= 0.0 || bs.y <= 0.0 {
                return Region::default();
            }
        }

        let correctvec = self.correct_small_vec_buf();

        let mut damage = resource.current.borrow_mut().accumulate_buffer_damage();
        let (transform, has_source, source) = {
            let current = resource.current.borrow();
            (
                current.transform,
                current.viewport.has_source,
                current.viewport.source,
            )
        };
        damage.transform(transform_from_wl(transform), bufsize.x, bufsize.y);

        if has_source {
            damage.intersect(&Region::from_box(&source));
        }

        damage.scale_vec(&Vector2D::new(
            bufsize.x / scaledsrcsize.x,
            bufsize.y / scaledsrcsize.y,
        ));
        damage.translate(&correctvec);

        // go from buffer coords in the damage to surface-local logical coords
        damage.scale_vec(&(surfsize / bufsize));

        if let Some(bs) = box_size {
            damage.intersect(&Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                bs,
            )));
        }

        damage
    }

    /// Destroys it.
    fn destroy(&self) {
        if !self.resource.valid() {
            return;
        }

        self.events.destroy.emit(());

        self.constraint.reset();

        let listener = std::mem::take(&mut self.listeners.borrow_mut().destroy);
        drop(listener);
        if let Some(resource) = self.resource.try_pin() {
            resource.desktop_surface.reset();
        }
        self.view.reset();
        self.inert.set(true);

        if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin_if_alive() {
            let is_this = renderer
                .last_cursor_data
                .borrow()
                .surf
                .as_ref()
                .is_some_and(|s| s.points_to(self));
            if is_this {
                renderer.last_cursor_data.borrow_mut().surf = None;
            }
        }

        self.resource.reset();

        log!(
            Debug,
            "CWLSurface {:x} called destroy()",
            self.self_.get().addr()
        );
    }

    /// Initializes it.
    fn init(&self) {
        let resource = self.resource.lock();
        if !resource.valid() {
            return;
        }

        rassert!(
            !resource.desktop_surface.valid(),
            "Attempted to duplicate CWLSurface ownership!"
        );

        resource.desktop_surface.set(self.self_.get());

        let this = self.self_.get();
        let listener = resource.events.destroy.listen(move |_| {
            if let Some(this) = this.try_pin() {
                this.destroy();
            }
        });
        self.listeners.borrow_mut().destroy = listener;

        log!(
            Debug,
            "CWLSurface {:x} called init()",
            self.self_.get().addr()
        );
    }

    /// The view.
    pub fn view(&self) -> ViewSp {
        self.view.lock()
    }

    /// The desktop component.
    fn desktop_component(&self) -> bool {
        self.view.valid()
    }

    /// Desktop components misc utils.
    pub fn get_surface_box_global(&self) -> Option<CBox> {
        if !self.desktop_component() {
            return None;
        }

        self.view.pin().surface_logical_box()
    }

    /// The append constraint.
    pub fn append_constraint(&self, constraint: Wp<PointerConstraint>) {
        self.constraint.set(constraint);
    }

    /// The constraint.
    pub fn constraint(&self) -> Sp<PointerConstraint> {
        self.constraint.lock()
    }

    /// The from resource.
    pub fn from_resource(surface: Sp<WlSurfaceResource>) -> Sp<WlSurface> {
        if !surface.valid() {
            return Sp::null();
        }
        surface.desktop_surface.lock()
    }

    /// The keyboard focusable.
    pub fn keyboard_focusable(&self) -> bool {
        let view = self.view.lock();
        if !view.valid() {
            return false;
        }
        if view.type_() == ViewType::Window
            || view.type_() == ViewType::Subsurface
            || view.type_() == ViewType::Popup
        {
            return true;
        }
        let ls = LayerSurface::from_view(view);
        if ls.valid() && ls.layer_surface.valid() {
            return ls
                .layer_surface
                .pin()
                .current
                .borrow()
                .keyboard_interactivity
                != layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE;
        }
        false
    }

    /// Sends the scale.
    pub fn send_scale(&self, scale: f32) {
        // FIXME: huge band-aid for weird ass shit ass behavior where unmap can call with the resource alive but underlying null
        if self.resource.expired() || !self.resource.pin().good() {
            return;
        }

        self.resource
            .pin()
            .send_preferred_scale(scale.ceil() as u32 as i32);
        PROTO_FRACTIONAL
            .pin()
            .send_scale(self.resource.lock(), scale);
    }

    /// Sends the transform.
    pub fn send_transform(&self, xform: wayland::WlOutputTransform) {
        if self.resource.expired() || !self.resource.pin().good() {
            return;
        }

        self.resource.pin().send_preferred_transform(xform);
    }
}
