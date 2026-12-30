// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// The `create_*` functions create the tree heads (`create_window`, `create_popup`, `create_layer`) and the children (`create_window_child`, `create_popup_child`, `create_layer_child`, with a `wl_subsurface`).
// `subsurface_size` is the size without a value type.
// The constructor's surface is the one assigned to the subsurface.
// The renderer is reached through `try_pin` (none is installed in tests): damage does nothing without it; `should_render_window` is the free function of render/renderer.rs, which needs no renderer.
// The destructor clears the children and listeners before the view's destroy event is emitted (member destruction order).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{
    LayerSurfaceSp, LayerSurfaceWp, MonitorSp, ViewSp, WindowSp, WindowWp,
};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::focusable::focusable::{FocusableBase, IFocusable};
use crate::desktop::view::popup::Popup;
use crate::desktop::view::surface_tree::popup_owner::IPopupOwner;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::{IView, ViewBase, ViewType};
use crate::desktop::view::wl_surface::WlSurface;
use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::subcompositor::WlSubsurfaceResource;
use crate::rassert;
use crate::render::renderer::{G_RENDERER, should_render_window};

/// The listeners of the subsurface.
#[derive(Default)]
pub struct SubsurfaceListeners {
    pub destroy_subsurface: ListenerHandle,
    pub commit_subsurface: ListenerHandle,
    pub map_subsurface: ListenerHandle,
    pub unmap_subsurface: ListenerHandle,
    pub new_subsurface: ListenerHandle,
}

/// The private geometry members of the subsurface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SubsurfaceGeometry {
    pub last_size: Vector2D,
    pub last_position: Vector2D,
    pub last_recheck_global_pos: Vector2D,
    pub last_recheck_global_size: Vector2D,
    pub has_last_recheck_geometry: bool,
}

/// The subsurface.
pub struct Subsurface {
    view: ViewBase,
    focusable: FocusableBase,
    /// The self.
    pub self_: Mut<Wp<Subsurface>>,
    /// The listeners.
    listeners: Mut<SubsurfaceListeners>,
    /// The subsurface.
    subsurface: Mut<Wp<WlSubsurfaceResource>>,
    /// The last size, the last position, the last rechecked global position and size,
    /// and whether there is a last rechecked geometry.
    geometry: Mut<SubsurfaceGeometry>,
    /// If null, means it's a dummy node.
    parent: Mut<Wp<Subsurface>>,
    /// The window parent.
    window_parent: Mut<WindowWp>,
    /// The popup parent.
    popup_parent: Mut<Wp<Popup>>,
    /// The layer surface parent.
    layer_surface_parent: Mut<LayerSurfaceWp>,
    /// The children.
    children: Mut<Vec<Sp<Subsurface>>>,
    /// The inert.
    inert: Mut<bool>,
}

impl Object for Subsurface {
    /// Cleans up when it is dropped, then the view's destruction follows.
    fn destructor(&self) {
        // Member destruction order (the children and listeners go before the base's emission).
        self.children.clear();
        let listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        drop(listeners);
        self.view.view_base_destructor();
    }
}

impl IFocusable for Subsurface {
    fn focusable_base(&self) -> &FocusableBase {
        &self.focusable
    }

    /// Focuses the available.
    fn focus_available(&self) -> bool {
        if !self.window_parent.expired() {
            let window = self.window_parent.lock();
            return IView::mapped(&*window)
                && IFocusable::accepts_input(&*window)
                && should_render_window(&window);
        }
        if let Some(popup) = self.popup_parent.try_pin() {
            return IView::mapped(&*popup) && popup.accepts_input();
        }
        if !self.layer_surface_parent.expired() {
            return self.layer_surface_parent.pin().focus_available();
        }
        if let Some(parent) = self.parent.try_pin() {
            return IView::mapped(&*parent) && parent.accepts_input();
        }

        false
    }
}

impl IView for Subsurface {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }

    /// The type .
    fn type_(&self) -> ViewType {
        ViewType::Subsurface
    }

    /// The mapped.
    fn mapped(&self) -> bool {
        let wl_surface = &self.view.wl_surface;
        wl_surface.valid() && {
            let resource = wl_surface.resource();
            resource.valid() && resource.mapped.get()
        }
    }

    /// The desktop component.
    fn desktop_component(&self) -> bool {
        true
    }

    /// The logical box.
    fn logical_box(&self) -> Option<CBox> {
        self.surface_logical_box()
    }

    /// The surface logical box.
    fn surface_logical_box(&self) -> Option<CBox> {
        if !IView::mapped(self) || !self.accepts_input() {
            return None;
        }

        Some(self.geometric_box(GeometricValueType::Current))
    }

    /// The cant lock cursor.
    fn cant_lock_cursor(&self) -> bool {
        if !self.window_parent.expired() {
            return self.window_parent.pin().cant_lock_cursor();
        }
        if let Some(popup) = self.popup_parent.try_pin() {
            return popup.cant_lock_cursor();
        }
        if !self.layer_surface_parent.expired() {
            return self.layer_surface_parent.pin().cant_lock_cursor();
        }
        if let Some(parent) = self.parent.try_pin() {
            return parent.cant_lock_cursor();
        }

        false
    }
}

impl IGeometric for Subsurface {
    /// The position.
    fn position(&self, _t: GeometricValueType) -> Vector2D {
        self.coords_global()
    }

    /// The size.
    fn size(&self, _t: GeometricValueType) -> Vector2D {
        let wl_surface = &self.view.wl_surface;
        if wl_surface.valid() {
            let resource = wl_surface.resource();
            if resource.valid() {
                return resource.current.borrow().size;
            }
        }

        self.geometry.borrow().last_size
    }

    /// The geometric box.
    fn geometric_box(&self, t: GeometricValueType) -> CBox {
        CBox::from_pos_size(self.position(t), self.size(t))
    }
}

hyperwm_utils::impl_castable!(Subsurface: dyn IView, dyn IFocusable, dyn IGeometric);

/// Damages a box while a renderer exists.
fn damage_box(box_: &CBox) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_box(box_);
    }
}

/// Damages a surface area while a renderer
/// exists.
fn damage_surface(surface: Sp<WlSurfaceResource>, x: f64, y: f64, scale: f64) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_surface(surface, x, y, scale);
    }
}

impl Subsurface {
    /// Creates the subsurface.
    fn new() -> Subsurface {
        Subsurface {
            view: ViewBase::new(WlSurface::create()),
            focusable: FocusableBase::new(),
            self_: Mut::new(Wp::null()),
            listeners: Mut::new(SubsurfaceListeners::default()),
            subsurface: Mut::new(Wp::null()),
            geometry: Mut::new(SubsurfaceGeometry::default()),
            parent: Mut::new(Wp::null()),
            window_parent: Mut::new(Wp::null()),
            popup_parent: Mut::new(Wp::null()),
            layer_surface_parent: Mut::new(Wp::null()),
            children: Mut::new(Vec::new()),
            inert: Mut::new(false),
        }
    }

    /// Initializes the view of a shared subsurface as a subsurface.
    fn init_view(subsurface: &Sp<Subsurface>) {
        subsurface.view.init_view(
            upcast!(subsurface.downgrade(), dyn IView),
            ViewType::Subsurface,
        );
    }

    /// The head of a window's tree (root dummy node).
    pub fn create_window(owner: WindowSp) -> Sp<Subsurface> {
        let subsurface = make_shared(Subsurface::new());
        subsurface.window_parent.set(owner.downgrade());
        subsurface.self_.set(subsurface.downgrade());

        subsurface.init_signals();
        subsurface.init_existing_subsurfaces(IView::wl_surface(&*owner).resource());
        Subsurface::init_view(&subsurface);
        subsurface
    }

    /// Creates the popup.
    pub fn create_popup(owner: Wp<Popup>) -> Sp<Subsurface> {
        let subsurface = make_shared(Subsurface::new());
        subsurface.popup_parent.set(owner.clone());
        subsurface.self_.set(subsurface.downgrade());
        subsurface.init_signals();
        subsurface.init_existing_subsurfaces(owner.pin().wl_surface().resource());
        Subsurface::init_view(&subsurface);
        subsurface
    }

    /// Creates the layer.
    pub fn create_layer(owner: LayerSurfaceSp) -> Sp<Subsurface> {
        let subsurface = make_shared(Subsurface::new());
        subsurface.layer_surface_parent.set(owner.downgrade());
        subsurface.self_.set(subsurface.downgrade());
        subsurface.init_signals();
        subsurface.init_existing_subsurfaces(owner.wl_surface().resource());
        Subsurface::init_view(&subsurface);
        subsurface
    }

    /// The common body of the `create` functions with a `wl_subsurface`
    /// once the parent member is set.
    fn finish_child(subsurface: &Sp<Subsurface>, p_subsurface: &Sp<WlSubsurfaceResource>) {
        subsurface.subsurface.set(p_subsurface.downgrade());
        subsurface.self_.set(subsurface.downgrade());
        subsurface.view.wl_surface.assign_with_owner(
            p_subsurface.surface.lock(),
            upcast!(subsurface.clone(), dyn IView),
        );
        subsurface.init_signals();
        subsurface.init_existing_subsurfaces(p_subsurface.surface.lock());
        Subsurface::init_view(subsurface);
        subsurface.sync_scale_transform();
    }

    /// A real node.
    pub fn create_window_child(
        p_subsurface: Sp<WlSubsurfaceResource>,
        owner: WindowSp,
    ) -> Sp<Subsurface> {
        let subsurface = make_shared(Subsurface::new());
        subsurface.window_parent.set(owner.downgrade());
        Subsurface::finish_child(&subsurface, &p_subsurface);
        subsurface
    }

    /// Creates the popup child.
    pub fn create_popup_child(
        p_subsurface: Sp<WlSubsurfaceResource>,
        owner: Wp<Popup>,
    ) -> Sp<Subsurface> {
        let subsurface = make_shared(Subsurface::new());
        subsurface.popup_parent.set(owner);
        Subsurface::finish_child(&subsurface, &p_subsurface);
        subsurface
    }

    /// Creates the layer child.
    pub fn create_layer_child(
        p_subsurface: Sp<WlSubsurfaceResource>,
        owner: LayerSurfaceSp,
    ) -> Sp<Subsurface> {
        let subsurface = make_shared(Subsurface::new());
        subsurface.layer_surface_parent.set(owner.downgrade());
        Subsurface::finish_child(&subsurface, &p_subsurface);
        subsurface
    }

    /// The from view.
    pub fn from_view(v: ViewSp) -> Sp<Subsurface> {
        if !v.valid() || v.type_() != ViewType::Subsurface {
            return Sp::null();
        }
        dynamic_pointer_cast::<Subsurface, _>(&v)
    }

    /// Initializes the signals.
    fn init_signals(&self) {
        let this = self.self_.get();
        if let Some(p_subsurface) = self.subsurface.try_pin() {
            let surface = p_subsurface.surface.pin();
            let mut l = SubsurfaceListeners::default();
            let t = this.clone();
            l.commit_subsurface = surface.events.commit.listen(move |_| t.pin().on_commit());
            let t = this.clone();
            l.destroy_subsurface = p_subsurface
                .events
                .destroy
                .listen(move |_| t.pin().on_destroy());
            let t = this.clone();
            l.map_subsurface = surface.events.map.listen(move |_| t.pin().on_map());
            let t = this.clone();
            l.unmap_subsurface = surface.events.unmap.listen(move |_| t.pin().on_unmap());
            let t = this.clone();
            l.new_subsurface = surface
                .events
                .new_subsurface
                .listen(move |resource| t.pin().on_new_subsurface(resource.clone()));
            self.listeners.set(l);
        } else {
            let t = this.clone();
            let handler = move |resource: &Sp<WlSubsurfaceResource>| {
                t.pin().on_new_subsurface(resource.clone())
            };
            let listener = if self.window_parent.valid() {
                IView::wl_surface(&*self.window_parent.pin())
                    .resource()
                    .events
                    .new_subsurface
                    .listen(handler)
            } else if self.popup_parent.valid() {
                self.popup_parent
                    .pin()
                    .wl_surface()
                    .resource()
                    .events
                    .new_subsurface
                    .listen(handler)
            } else if !self.layer_surface_parent.expired() {
                self.layer_surface_parent
                    .pin()
                    .wl_surface()
                    .resource()
                    .events
                    .new_subsurface
                    .listen(handler)
            } else {
                rassert!(false, "?");
                return;
            };
            self.listeners.borrow_mut().new_subsurface = listener;
        }
    }

    /// Checks the sibling damage.
    fn check_sibling_damage(&self) {
        let Some(parent) = self.parent.try_pin() else {
            return; // ??????????
        };

        let window = self.window_parent.lock();
        let scale = if window.valid() && window.backend().is_x11() {
            1.0 / window.backend().surface_scale()
        } else {
            1.0
        };

        for n in parent.children.snapshot() {
            if n.points_to(self) {
                continue;
            }

            let coords = n.coords_global();
            damage_surface(n.view.wl_surface.resource(), coords.x, coords.y, scale);
        }
    }

    /// Rechecks the damage for subsurfaces.
    pub fn recheck_damage_for_subsurfaces(&self, depth: i32) {
        if depth > 32 {
            return;
        }

        for n in self.children.snapshot() {
            let coords = n.coords_global();
            let size = n.subsurface_size();

            let g = n.geometry.get();
            let geometryunchanged = g.has_last_recheck_geometry
                && coords.x == g.last_recheck_global_pos.x
                && coords.y == g.last_recheck_global_pos.y
                && size.x == g.last_recheck_global_size.x
                && size.y == g.last_recheck_global_size.y;

            if !geometryunchanged {
                // damage the old area to clear stale pixels
                if g.has_last_recheck_geometry {
                    let mut b =
                        CBox::from_pos_size(g.last_recheck_global_pos, g.last_recheck_global_size);
                    b.expand(4.0);
                    damage_box(&b);
                }

                {
                    let mut ng = n.geometry.borrow_mut();
                    ng.last_recheck_global_pos = coords;
                    ng.last_recheck_global_size = size;
                    ng.has_last_recheck_geometry = true;
                }

                // damage the new area
                let mut b = CBox::from_pos_size(coords, size);
                b.expand(4.0);
                damage_box(&b);
            }

            // recurse into children to handle nested subsurface trees
            n.recheck_damage_for_subsurfaces(depth + 1);
        }
    }

    /// Handles a commit of the surface.
    pub fn on_commit(&self) {
        // no damaging if it's not visible
        if !self.window_parent.expired() {
            let window = self.window_parent.lock();
            if !IView::mapped(&*window) || !window.workspace.get().visible() {
                self.geometry.borrow_mut().last_size =
                    self.view.wl_surface.resource().current.borrow().size;

                thread_local! {
                    static PLOGDAMAGE: ConfigValue<i64> = ConfigValue::new("debug:log_damage");
                }
                if PLOGDAMAGE.with(|p| p.get()) != 0 {
                    // The window is logged by its address.
                    log!(
                        Debug,
                        "Refusing to commit damage from a subsurface of {:x} because it's invisible.",
                        window.addr()
                    );
                }
                return;
            }
        }

        let coords = self.coords_global();

        damage_surface(self.view.wl_surface.resource(), coords.x, coords.y, 1.0);

        if let Some(popup) = self.popup_parent.try_pin()
            && !popup.inert()
            && popup.wl_surface().valid()
        {
            popup.recheck_tree();
        }
        if !self.window_parent.expired() {
            // I hate you firefox why are you doing this
            self.window_parent.pin().popup_head().recheck_tree();
        }

        // I do not think this is correct, but it solves a lot of issues with some apps (e.g. firefox)
        self.check_sibling_damage();

        let current_size = self.view.wl_surface.resource().current.borrow().size;
        let position = self.subsurface.pin().position.get();
        let g = self.geometry.get();
        if g.last_size != current_size || g.last_position != position {
            self.damage_last_area();
            let mut g = self.geometry.borrow_mut();
            g.last_size = current_size;
            g.last_position = position;
        }
    }

    /// Handles the destruction of the object.
    pub fn on_destroy(&self) {
        // destroy children
        self.children.clear();

        self.inert.set(true);

        if !self.subsurface.valid() {
            return; // dummy node, nothing to do, it's the parent dying
        }

        // kill ourselves
        let parent = self.parent.pin();
        parent.children.erase_if(|other| other.points_to(self));
    }

    /// Handles a new subsurface.
    pub fn on_new_subsurface(&self, p_subsurface: Sp<WlSubsurfaceResource>) {
        let mut psubsurface: Wp<Subsurface> = Wp::null();

        if !self.window_parent.expired() {
            let s = Subsurface::create_window_child(p_subsurface, self.window_parent.lock());
            psubsurface = s.downgrade();
            self.children.push(s);
        } else if self.popup_parent.valid() {
            let s = Subsurface::create_popup_child(p_subsurface, self.popup_parent.get());
            psubsurface = s.downgrade();
            self.children.push(s);
        } else if !self.layer_surface_parent.expired() {
            let s = Subsurface::create_layer_child(p_subsurface, self.layer_surface_parent.lock());
            psubsurface = s.downgrade();
            self.children.push(s);
        }

        psubsurface.pin().self_.set(psubsurface.clone());

        rassert!(psubsurface.valid(), "?");

        psubsurface.pin().parent.set(self.self_.get());
    }

    /// Handles the view being mapped.
    pub fn on_map(&self) {
        {
            let size = self.view.wl_surface.resource().current.borrow().size;
            let position = self.subsurface.pin().position.get();
            let mut g = self.geometry.borrow_mut();
            g.last_size = size;
            g.last_position = position;
            g.has_last_recheck_geometry = false;
        }

        let coords = self.coords_global();
        let mut b = CBox::from_pos_size(coords, self.geometry.borrow().last_size);
        b.expand(4.0);
        damage_box(&b);

        if !self.window_parent.expired() {
            self.window_parent
                .pin()
                .update_surface_scale_transform_details(false);
        } else if !self.layer_surface_parent.expired() {
            self.layer_surface_parent
                .pin()
                .update_surface_scale_transform_details();
        }
    }

    /// Handles the view being unmapped.
    pub fn on_unmap(&self) {
        self.damage_last_area();

        self.geometry.borrow_mut().has_last_recheck_geometry = false;

        if self.view.wl_surface.resource() == focus_state().surface() {
            G_INPUT_MANAGER.pin().release_all_mouse_buttons();
        }

        G_INPUT_MANAGER.pin().simulate_mouse_movement();

        // TODO: should this remove children? Currently it won't, only on .destroy
    }

    /// Damages the last area.
    fn damage_last_area(&self) {
        let g = self.geometry.get();
        let coords = self.coords_global() + g.last_position - self.subsurface.pin().position.get();

        // The maximum damage size is computed and then the last size is damaged; the unused value is kept for the record only.
        let _max_damage_size = {
            let wl_surface = &self.view.wl_surface;
            let resource = if wl_surface.valid() {
                wl_surface.resource()
            } else {
                Sp::null()
            };
            if resource.valid() {
                let current = resource.current.borrow().size;
                Vector2D::new(g.last_size.x.max(current.x), g.last_size.y.max(current.y))
            } else {
                g.last_size
            }
        };

        let mut b = CBox::from_pos_size(coords, g.last_size);
        b.expand(4.0);
        damage_box(&b);
    }

    /// The coords relative to parent.
    pub fn coords_relative_to_parent(&self) -> Vector2D {
        match self.subsurface.try_pin() {
            Some(s) => s.pos_relative_to_parent(),
            None => Vector2D::default(),
        }
    }

    /// The coords global.
    pub fn coords_global(&self) -> Vector2D {
        let mut coords = self.coords_relative_to_parent();

        if !self.window_parent.expired() {
            coords += self
                .window_parent
                .pin()
                .position(GeometricValueType::Current);
        } else if let Some(popup) = self.popup_parent.try_pin() {
            coords += popup.coords_global();
        } else if !self.layer_surface_parent.expired() {
            coords += self
                .layer_surface_parent
                .pin()
                .position(GeometricValueType::Current);
        }

        coords
    }

    /// Initializes the existing subsurfaces.
    fn init_existing_subsurfaces(&self, surface: Sp<WlSurfaceResource>) {
        for s in surface.subsurfaces.snapshot() {
            let Some(sub) = s.try_pin() else {
                continue;
            };
            if sub.surface.pin().desktop_surface.valid()
            /* already assigned */
            {
                continue;
            }
            self.on_new_subsurface(s.lock());
        }
    }

    /// Syncs the scale transform.
    fn sync_scale_transform(&self) {
        let p_monitor: MonitorSp = if !self.window_parent.expired() {
            self.window_parent.pin().monitor.lock()
        } else if let Some(popup) = self.popup_parent.try_pin() {
            popup.get_monitor()
        } else if !self.layer_surface_parent.expired() {
            self.layer_surface_parent.pin().monitor.lock()
        } else {
            Sp::null()
        };

        if !p_monitor.valid() {
            return;
        }

        self.view.wl_surface.send_scale(p_monitor.scale.get());
        self.view
            .wl_surface
            .send_transform(p_monitor.transform.get());
    }

    /// The subsurface size.
    pub fn subsurface_size(&self) -> Vector2D {
        self.view.wl_surface.resource().current.borrow().size
    }

    /// The all children count.
    pub fn all_children_count(&self) -> usize {
        self.count_children(false)
    }

    /// The all mapped children count.
    pub fn all_mapped_children_count(&self) -> usize {
        self.count_children(true)
    }

    /// Counts the children.
    fn count_children(&self, only_mapped: bool) -> usize {
        let mut count = 0;
        let mut subsurfaces: Vec<Sp<Subsurface>> = vec![self.self_.lock()];

        let mut i = 0;
        while i < subsurfaces.len() {
            let subsurface = subsurfaces[i].clone();
            i += 1;
            if !subsurface.valid() {
                continue;
            }

            for c in subsurface.children.snapshot() {
                if !c.valid() {
                    continue;
                }

                let mapped = IView::mapped(&*c);
                subsurfaces.push(c);
                if !only_mapped || mapped {
                    count += 1;
                }
            }
        }

        count
    }

    /// The children (read by the tree's
    /// walkers and the tests).
    pub fn children(&self) -> Vec<Sp<Subsurface>> {
        self.children.snapshot()
    }

    /// The parent.
    pub fn parent(&self) -> Sp<Subsurface> {
        self.parent.lock()
    }

    /// Whether inert.
    pub fn is_inert(&self) -> bool {
        self.inert.get()
    }
}
