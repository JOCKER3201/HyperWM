// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// `create_window`, `create_layer` and `create_child` create a popup for a window, a layer surface or a parent popup.
// `breadthfirst` takes a closure that captures its data; the helper takes a slice.
// The constructor hands the popup to its animation controller: popups are built with `make_shared_cyclic`.
// The tree caches live in one `Mut<PopupTreeCache>`; `popup_tree_extents()` returns the box by value.
// `popup_size` is the size without a value type.
// The renderer is reached through `try_pin` (none is installed in tests): damage and snapshots go through it (no damage, a null snapshot without it); `should_render_window` is the free function of render/renderer.rs.
// The destructor unassigns the surface; the children and the subsurface head go next and the view's destroy event is emitted last (member and base destruction order).
// This file also declares the modules of the directory `popup/` beside this file.

use std::rc::Rc;

use hyperwm_protocols::wlr_layer_shell_unstable_v1 as layer_shell;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::animation::animation_manager as animation;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{
    LayerSurfaceSp, LayerSurfaceWp, MonitorSp, ViewSp, WindowSp, WindowWp,
};
use crate::desktop::state::fading_out_state::fading_out_state;
use crate::desktop::state::popup_fadeout::PopupFadeout;
use crate::desktop::types::multi_animated_variable::MultiAVarContainer;
use crate::desktop::view::animation_controllers::popup_animation_controller::PopupAnimationController;
use crate::desktop::view::focusable::focusable::{FocusableBase, IFocusable};
use crate::desktop::view::popup::popup_backend::IPopupBackend;
use crate::desktop::view::subsurface::Subsurface;
use crate::desktop::view::surface_tree::subsurface_owner::{ISubsurfaceOwner, SubsurfaceOwner};
use crate::desktop::view::types::alpha_modifiable::{AlphaModifiableProp, IAlphaModifiable};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::{IView, ViewBase, ViewType};
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::animated_variable::AVarDamagePolicy;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::rassert;
use crate::render::renderer::{G_RENDERER, SceneMode, should_render_window};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The popup alpha.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PopupAlpha {
    #[default]
    Fade = 0,
    Last,
}

/// The listeners of the popup.
#[derive(Default)]
pub struct PopupListeners {
    pub new_popup: ListenerHandle,
    pub destroy: ListenerHandle,
    pub map: ListenerHandle,
    pub unmap: ListenerHandle,
    pub commit: ListenerHandle,
    pub dismissed: ListenerHandle,
    pub reposition: ListenerHandle,
}

/// The tree caches of a popup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PopupTreeCache {
    pub cached_tree_extents: CBox,
    pub tree_extents_cache_dirty: bool,
    pub cached_tree_popup_count: usize,
    pub tree_popup_count_cache_dirty: bool,
    pub cached_tree_mapped_popup_count: usize,
    pub tree_mapped_popup_count_cache_dirty: bool,
}

impl Default for PopupTreeCache {
    fn default() -> Self {
        PopupTreeCache {
            cached_tree_extents: CBox::default(),
            tree_extents_cache_dirty: true,
            cached_tree_popup_count: 0,
            tree_popup_count_cache_dirty: true,
            cached_tree_mapped_popup_count: 0,
            tree_mapped_popup_count_cache_dirty: true,
        }
    }
}

/// The popup.
pub struct Popup {
    view: ViewBase,
    focusable: FocusableBase,
    subsurface_owner: SubsurfaceOwner,
    /// The self.
    pub self_: Mut<Wp<Popup>>,
    /// The animation controller.
    pub animation_controller: PopupAnimationController,
    /// T1 owners, each popup has to have one of these.
    window_owner: Mut<WindowWp>,
    /// The layer owner.
    layer_owner: Mut<LayerSurfaceWp>,
    /// T2 owners.
    parent: Mut<Wp<Popup>>,
    /// The backend.
    backend: Mut<Sp<dyn IPopupBackend>>,
    /// The last size.
    last_size: Mut<Vector2D>,
    /// The last pos.
    last_pos: Mut<Vector2D>,
    /// The requested reposition.
    requested_reposition: Mut<bool>,
    /// The mapped.
    mapped_: Mut<bool>,
    /// The inert.
    inert_: Mut<bool>,
    /// The `mutable` tree caches.
    cache: Mut<PopupTreeCache>,
    /// Fade in/out.
    alpha_: MultiAVarContainer<f32, u8>,
    /// The children.
    children: Mut<Vec<Sp<Popup>>>,
    /// The listeners.
    listeners: Mut<PopupListeners>,
    /// Whether the surface was reset (when the popup was destroyed).
    wl_surface_reset: Mut<bool>,
}

impl Object for Popup {
    /// Cleans up when it is dropped, then the view's destruction follows.
    fn destructor(&self) {
        let wl_surface = self.wl_surface();
        if wl_surface.valid() {
            wl_surface.unassign();
        }

        // Member destruction order: the children, then the subsurface owner, before the view's destroy event is emitted.
        self.children.clear();
        self.subsurface_owner.reset_subsurface_head();

        self.view.view_base_destructor();
    }
}

impl IFocusable for Popup {
    fn focusable_base(&self) -> &FocusableBase {
        &self.focusable
    }

    /// Focuses the available.
    fn focus_available(&self) -> bool {
        let wl_surface = self.wl_surface();
        if !wl_surface.valid() || !wl_surface.resource().valid() {
            return false;
        }

        if !self.window_owner.expired() {
            let window = self.window_owner.lock();
            return IView::mapped(&*window)
                && IFocusable::accepts_input(&*window)
                && should_render_window(&window);
        }

        if !self.layer_owner.expired() {
            let layer = self.layer_owner.pin();
            return layer.mapped() && layer.accepts_input();
        }

        if let Some(parent) = self.parent.try_pin() {
            return parent.mapped() && parent.accepts_input();
        }

        false
    }
}

impl IView for Popup {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }

    /// The surface of the popup (reset when the popup is destroyed).
    fn wl_surface(&self) -> Sp<WlSurface> {
        if self.wl_surface_reset.get() {
            return Sp::null();
        }
        self.view.wl_surface.clone()
    }

    /// The resource.
    fn resource(&self) -> Sp<WlSurfaceResource> {
        let wl_surface = self.wl_surface();
        if wl_surface.valid() {
            wl_surface.resource()
        } else {
            Sp::null()
        }
    }

    /// The type .
    fn type_(&self) -> ViewType {
        ViewType::Popup
    }

    /// The mapped.
    fn mapped(&self) -> bool {
        self.mapped_.get()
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
        if !self.mapped() || !self.accepts_input() || !self.alpha_non_zero() {
            return None;
        }

        Some(self.geometric_box(GeometricValueType::Current))
    }

    /// The cant lock cursor.
    fn cant_lock_cursor(&self) -> bool {
        if !self.window_owner.expired() {
            return self.window_owner.pin().cant_lock_cursor();
        }
        if !self.layer_owner.expired() {
            return self.layer_owner.pin().cant_lock_cursor();
        }
        if let Some(parent) = self.parent.try_pin() {
            return parent.cant_lock_cursor();
        }

        false
    }
}

impl IGeometric for Popup {
    /// The position.
    fn position(&self, _t: GeometricValueType) -> Vector2D {
        self.coords_global()
    }

    /// The size.
    fn size(&self, _t: GeometricValueType) -> Vector2D {
        self.popup_size()
    }

    /// The geometric box.
    fn geometric_box(&self, t: GeometricValueType) -> CBox {
        CBox::from_pos_size(self.position(t), self.size(t))
    }
}

impl IAlphaModifiable for Popup {
    /// The alpha.
    fn alpha(&self) -> &MultiAVarContainer<f32, u8> {
        &self.alpha_
    }

    /// The alpha generic to key.
    fn alpha_generic_to_key(&self, p: AlphaModifiableProp) -> Option<u8> {
        match p {
            AlphaModifiableProp::Fade => Some(PopupAlpha::Fade as u8),

            // this is here to suppress the warning
            AlphaModifiableProp::Last => None,
        }
    }
}

impl ISubsurfaceOwner for Popup {
    fn subsurface_owner(&self) -> &SubsurfaceOwner {
        &self.subsurface_owner
    }
}

hyperwm_utils::impl_castable!(
    Popup: dyn IView,
    dyn IFocusable,
    dyn IGeometric,
    dyn IAlphaModifiable,
    dyn ISubsurfaceOwner
);

/// Damages a box while a renderer exists.
fn damage_box(box_: &CBox) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_box(box_);
    }
}

/// Damages a surface area while a renderer exists.
fn damage_surface(surface: Sp<WlSurfaceResource>, x: f64, y: f64) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_surface(surface, x, y, 1.0);
    }
}

impl Popup {
    /// Creates the popup.
    fn new(this: &Wp<Popup>) -> Popup {
        Popup {
            view: ViewBase::new(WlSurface::create()),
            focusable: FocusableBase::new(),
            subsurface_owner: SubsurfaceOwner::new(),
            self_: Mut::new(Wp::null()),
            animation_controller: PopupAnimationController::new(this.clone()),
            window_owner: Mut::new(Wp::null()),
            layer_owner: Mut::new(Wp::null()),
            parent: Mut::new(Wp::null()),
            backend: Mut::new(Sp::null()),
            last_size: Mut::new(Vector2D::default()),
            last_pos: Mut::new(Vector2D::default()),
            requested_reposition: Mut::new(false),
            mapped_: Mut::new(false),
            inert_: Mut::new(false),
            cache: Mut::new(PopupTreeCache::default()),
            alpha_: MultiAVarContainer::new(PopupAlpha::Last as usize),
            children: Mut::new(Vec::new()),
            listeners: Mut::new(PopupListeners::default()),
            wl_surface_reset: Mut::new(false),
        }
    }

    /// Initializes the view of a shared popup as a popup.
    fn init_view(popup: &Sp<Popup>) {
        popup
            .view
            .init_view(upcast!(popup.downgrade(), dyn IView), ViewType::Popup);
    }

    /// Dummy head node.
    pub fn create_window(owner: WindowSp) -> Sp<Popup> {
        let popup = make_shared_cyclic(Popup::new);
        popup.window_owner.set(owner.downgrade());
        popup.self_.set(popup.downgrade());
        popup.init_all_signals();
        Popup::init_view(&popup);
        popup
    }

    /// Dummy head node.
    pub fn create_layer(owner: LayerSurfaceSp) -> Sp<Popup> {
        let popup = make_shared_cyclic(Popup::new);
        popup.layer_owner.set(owner.downgrade());
        popup.self_.set(popup.downgrade());
        popup.init_all_signals();
        Popup::init_view(&popup);
        popup
    }

    /// A real node.
    pub fn create_child(backend: Sp<dyn IPopupBackend>, owner: Wp<Popup>) -> Sp<Popup> {
        let popup = make_shared_cyclic(Popup::new);
        popup.backend.set(backend.clone());
        popup.window_owner.set(owner.pin().window_owner.get());
        popup.layer_owner.set(owner.pin().layer_owner.get());
        popup.parent.set(owner);
        popup.self_.set(popup.downgrade());
        popup
            .wl_surface()
            .assign_with_owner(backend.surface(), upcast!(popup.clone(), dyn IView));

        popup.last_size.set(backend.surface_geometry().size());
        popup.reposition();

        popup.init_all_signals();
        Popup::init_view(&popup);
        popup
    }

    /// The from view.
    pub fn from_view(v: ViewSp) -> Sp<Popup> {
        if !v.valid() || v.type_() != ViewType::Popup {
            return Sp::null();
        }
        dynamic_pointer_cast::<Popup, _>(&v)
    }

    /// Initializes the all signals.
    fn init_all_signals(&self) {
        animation::mgr().pin().create_animation(
            &0.0f32,
            self.alpha_.get(PopupAlpha::Fade as u8),
            animation_tree()
                .pin()
                .get_animation_property_config("fadePopupsIn"),
            AVarDamagePolicy::None,
        );
        let this = self.self_.get();
        self.alpha_
            .get(PopupAlpha::Fade as u8)
            .pin()
            .set_update_callback(Rc::new(move |_| {
                //
                if let Some(this) = this.try_pin() {
                    damage_box(&CBox::from_pos_size(
                        this.coords_global(),
                        this.popup_size(),
                    ));
                }
            }));
        let this = self.self_.get();
        self.alpha_
            .get(PopupAlpha::Fade as u8)
            .pin()
            .set_callback_on_end(
                Rc::new(move |_| {
                    let Some(popup) = this.try_pin() else {
                        return;
                    };
                    if popup.inert() {
                        let p = this.clone();
                        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                            let Some(p) = p.try_pin() else {
                                return;
                            };
                            damage_box(&CBox::from_pos_size(p.coords_global(), p.popup_size()));
                            p.fully_destroy();
                        });
                    }
                }),
                false,
            );

        let backend = self.backend.get();
        if !backend.valid() {
            return;
        }

        let this = self.self_.get();
        let mut l = PopupListeners::default();
        let t = this.clone();
        l.reposition = backend
            .events()
            .reposition
            .listen(move |_| t.pin().on_reposition());
        let t = this.clone();
        l.map = backend.events().map.listen(move |_| t.pin().on_map());
        let t = this.clone();
        l.unmap = backend.events().unmap.listen(move |_| t.pin().on_unmap());
        let t = this.clone();
        l.dismissed = backend
            .events()
            .dismissed
            .listen(move |_| t.pin().on_unmap());
        let t = this.clone();
        l.destroy = backend
            .events()
            .destroy
            .listen(move |_| t.pin().on_destroy());
        let t = this.clone();
        l.commit = backend
            .events()
            .commit
            .listen(move |_| t.pin().on_commit(false));
        let t = this.clone();
        l.new_popup = backend
            .events()
            .new_popup
            .listen(move |backend| t.pin().on_new_popup(backend.clone()));
        self.listeners.set(l);
    }

    /// Handles a new popup.
    pub fn on_new_popup(&self, popup: Sp<dyn IPopupBackend>) {
        let p = Popup::create_child(popup, self.self_.get());
        self.children.push(p.clone());
        p.self_.set(p.downgrade());

        self.invalidate_tree_extents_cache();

        log!(Debug, "New popup at {:x}", self.self_.get().addr());
    }

    /// Handles the destruction of the object.
    pub fn on_destroy(&self) {
        self.inert_.set(true);

        self.invalidate_tree_extents_cache();

        if !self.parent.valid() {
            return; // head node
        }

        self.subsurface_owner.reset_subsurface_head();
        self.children.clear();
        // Resetting the surface drops the popup's only reference: the surface is unassigned now and `wl_surface()` returns null from here on.
        self.view.wl_surface.unassign();
        self.wl_surface_reset.set(true);

        {
            let (map, unmap, commit, new_popup) = {
                let mut l = self.listeners.borrow_mut();
                (
                    std::mem::take(&mut l.map),
                    std::mem::take(&mut l.unmap),
                    std::mem::take(&mut l.commit),
                    std::mem::take(&mut l.new_popup),
                )
            };
            drop((map, unmap, commit, new_popup));
        }

        self.fully_destroy();
    }

    /// The fully destroy.
    fn fully_destroy(&self) {
        log!(
            Debug,
            "popup {:x} fully destroying",
            self.self_.get().addr()
        );

        self.invalidate_tree_extents_cache();

        let parent = self.parent.pin();
        parent.children.erase_if(|other| other.points_to(self));
    }

    /// Handles the view being mapped.
    pub fn on_map(&self) {
        if self.mapped_.get() {
            return;
        }

        self.mapped_.set(true);
        self.last_size.set(self.backend.pin().surface_size());

        let coords = self.coords_global();
        let pmonitor = monitor_state().query().vec(coords).run();

        let mut b = self.wl_surface().resource().extends();
        b.translate(&coords).expand(4.0);
        damage_box(&b);

        self.last_pos.set(self.coords_relative_to_parent());

        self.invalidate_tree_extents_cache();

        G_INPUT_MANAGER.pin().simulate_mouse_movement();

        self.subsurface_owner
            .set_subsurface_head(Subsurface::create_popup(self.self_.get()));

        //unconstrain();
        self.send_scale();
        self.wl_surface()
            .resource()
            .breadthfirst(&mut |s, _offset| {
                s.enter(pmonitor.self_.lock());
            });

        if !self.layer_owner.expired() {
            let layer = self.layer_owner.pin();
            if layer.layer.get() < layer_shell::ZwlrLayerShellV1Layer::TOP.0
                && let Some(monitor) = layer.monitor.try_pin()
            {
                monitor.blur_fb_dirty.set(true);
            }
        }

        let fade = self.alpha_.get(PopupAlpha::Fade as u8);
        fade.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("fadePopupsIn"),
        );
        fade.pin().set_value_and_warp(0.0);
        fade.pin().assign(1.0);

        log!(Debug, "popup {:x}: mapped", self.self_.get().addr());
    }

    /// Handles the view being unmapped.
    pub fn on_unmap(&self) {
        if !self.mapped_.get() {
            return;
        }

        let backend = self.backend.get();
        if !backend.valid() || !IPopupBackend::valid(&*backend) {
            log!(Err, "Popup: orphaned (no surface/resource) and unmaps??");
            self.on_destroy();
            return;
        }

        log!(Debug, "popup {:x}: unmapped", self.self_.get().addr());

        // if the popup committed a different size right now, we also need to damage the old size.
        let surface_size = backend.surface_size();
        let last_size = self.last_size.get();
        let max_damage_size = Vector2D::new(
            last_size.x.max(surface_size.x),
            last_size.y.max(surface_size.y),
        );

        self.last_size.set(surface_size);
        self.last_pos.set(self.coords_relative_to_parent());

        self.invalidate_tree_extents_cache();

        let coords = self.coords_global();

        let mut b = self.wl_surface().resource().extends();
        b.translate(&coords).expand(4.0);
        damage_box(&b);

        // damage the last popup's explicit max size as well
        let mut b = CBox::from_pos_size(coords, max_damage_size);
        b.expand(4.0);
        damage_box(&b);

        self.last_size.set(max_damage_size);

        let snapshot = G_RENDERER
            .try_pin()
            .map(|r| r.make_snapshot_fb_popup(self.self_.get(), SceneMode::Monitor))
            .unwrap_or_default();
        let workspace_snapshot = G_RENDERER
            .try_pin()
            .map(|r| r.make_snapshot_fb_popup(self.self_.get(), SceneMode::WorkspaceWindows))
            .unwrap_or_default();
        let sourcealpha = self.alpha_.get(PopupAlpha::Fade as u8).pin().value();

        let fade = self.alpha_.get(PopupAlpha::Fade as u8);
        fade.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("fadePopupsOut"),
        );
        fade.pin().set_value_and_warp(1.0);
        fade.pin().assign(0.0);

        fading_out_state().add(upcast!(
            PopupFadeout::create(
                &self.self_.lock(),
                snapshot,
                sourcealpha,
                workspace_snapshot
            ),
            dyn crate::desktop::state::fadeout::IFadeout
        ));

        self.mapped_.set(false);

        self.subsurface_owner.reset_subsurface_head();

        if !self.layer_owner.expired() {
            let layer = self.layer_owner.pin();
            if layer.layer.get() < layer_shell::ZwlrLayerShellV1Layer::TOP.0
                && let Some(monitor) = layer.monitor.try_pin()
            {
                monitor.blur_fb_dirty.set(true);
            }
        }

        // damage all children
        self.breadthfirst(&mut |p| {
            if !p.backend.valid() {
                return;
            }

            let b = CBox::from_pos_size(p.coords_global(), p.popup_size());
            damage_box(&b);
        });

        // TODO: probably refocus, but without a motion event?
        // if the popup's surface had the seat's keyboard or pointer focus, simulate a mouse movement (not done)
    }

    /// Handles a commit of the surface.
    pub fn on_commit(&self, ignore_siblings: bool) {
        let backend = self.backend.get();
        if !backend.valid() || !IPopupBackend::valid(&*backend) {
            log!(Err, "Popup: orphaned (no surface/resource) and commits??");
            self.on_destroy();
            return;
        }

        if backend.initial_commit() {
            backend.schedule_configure();
            return;
        }

        if !self.window_owner.expired() {
            let window = self.window_owner.lock();
            if !IView::mapped(&*window) || !window.workspace.get().visible() {
                let prev_size = self.last_size.get();
                self.last_size.set(backend.surface_size());

                if prev_size != self.last_size.get() {
                    self.invalidate_tree_extents_cache();
                }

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

        if !backend.mapped() {
            return;
        }

        let coords = self.coords_global();
        let coordslocal = self.coords_relative_to_parent();

        if self.last_size.get() != backend.surface_size()
            || self.requested_reposition.get()
            || self.last_pos.get() != coordslocal
        {
            let mut b = CBox::from_pos_size(
                self.local_to_global(self.last_pos.get()),
                self.last_size.get(),
            );
            b.expand(4.0);
            damage_box(&b);
            self.last_size.set(backend.surface_size());
            let b = CBox::from_pos_size(coords, self.last_size.get());
            damage_box(&b);

            self.last_pos.set(coordslocal);

            self.invalidate_tree_extents_cache();
        }

        let head = self.subsurface_owner.subsurface_head();
        if !ignore_siblings && head.valid() {
            head.recheck_damage_for_subsurfaces(0);
        }

        damage_surface(self.wl_surface().resource(), coords.x, coords.y);

        self.requested_reposition.set(false);

        if !self.layer_owner.expired() {
            let layer = self.layer_owner.pin();
            if layer.layer.get() < layer_shell::ZwlrLayerShellV1Layer::TOP.0
                && let Some(monitor) = layer.monitor.try_pin()
            {
                monitor.blur_fb_dirty.set(true);
            }
        }
    }

    /// Handles the repositioning.
    pub fn on_reposition(&self) {
        log!(
            Debug,
            "Popup {:x} requests reposition",
            self.self_.get().addr()
        );

        self.requested_reposition.set(true);

        self.invalidate_tree_extents_cache();

        self.reposition();
    }

    /// The reposition.
    fn reposition(&self) {
        let coords = self.t1_parent_coords();
        let pmonitor = monitor_state().query().vec(coords).run();

        if !pmonitor.valid() {
            return;
        }

        let available = if self.window_owner.valid() {
            pmonitor.logical_box_minus_reserved()
        } else {
            pmonitor.logical_box()
        };
        self.backend.pin().apply_positioning(available, coords);
    }

    /// The t1 owner.
    pub fn get_t1_owner(&self) -> Sp<WlSurface> {
        if self.window_owner.valid() {
            IView::wl_surface(&*self.window_owner.pin())
        } else {
            self.layer_owner.pin().wl_surface()
        }
    }

    /// The window owner.
    pub fn window_owner(&self) -> WindowSp {
        self.window_owner.lock()
    }

    /// The layer owner.
    pub fn layer_owner(&self) -> LayerSurfaceSp {
        self.layer_owner.lock()
    }

    /// The coords relative to parent.
    pub fn coords_relative_to_parent(&self) -> Vector2D {
        let mut offset = Vector2D::default();

        let backend = self.backend.get();
        if !backend.valid() || !IPopupBackend::valid(&*backend) {
            return self.last_pos.get();
        }

        let mut current: Sp<Popup> = self.self_.lock();
        offset -= current.backend.pin().surface_geometry().pos();

        while current.parent.valid() && current.backend.valid() {
            let surface = current.wl_surface();
            if !surface.valid() || !surface.resource().valid() {
                return self.last_pos.get();
            }

            offset += surface.resource().current.borrow().offset;
            offset += current.backend.pin().popup_geometry().pos();

            let next = current.parent.lock();
            current = next;
        }

        offset
    }

    /// The coords global.
    pub fn coords_global(&self) -> Vector2D {
        self.local_to_global(self.coords_relative_to_parent())
    }

    /// The local to global.
    fn local_to_global(&self, rel: Vector2D) -> Vector2D {
        self.t1_parent_coords() + rel
    }

    /// The t1 parent coords.
    fn t1_parent_coords(&self) -> Vector2D {
        if !self.window_owner.expired() {
            return self
                .window_owner
                .pin()
                .position(GeometricValueType::Current);
        }
        if !self.layer_owner.expired() {
            return self.layer_owner.pin().position(GeometricValueType::Current);
        }

        rassert!(false, "?");
        Vector2D::default()
    }

    /// Invalidates the tree extents cache.
    fn invalidate_tree_extents_cache(&self) {
        let head = self.popup_head();
        if !head.valid() {
            return;
        }

        let mut cache = head.cache.borrow_mut();
        cache.tree_extents_cache_dirty = true;
        cache.tree_popup_count_cache_dirty = true;
        cache.tree_mapped_popup_count_cache_dirty = true;
    }

    /// Rechecks the tree.
    pub fn recheck_tree(&self) {
        let mut curr: Sp<Popup> = self.self_.lock();
        while curr.parent.valid() {
            let next = curr.parent.lock();
            curr = next;
        }

        curr.recheck_children_recursive();
    }

    /// Rechecks the children recursive.
    fn recheck_children_recursive(&self) {
        if self.inert_.get() || !self.wl_surface().valid() {
            return;
        }

        let cpy: Vec<Wp<Popup>> = self
            .children
            .snapshot()
            .iter()
            .map(|el| el.downgrade())
            .collect();
        for c in &cpy {
            let Some(cp) = c.try_pin() else {
                continue;
            };
            if !cp.mapped() || !cp.accepts_input() || !cp.alpha_non_zero() {
                continue;
            }
            drop(cp);

            // keep ref, onCommit can call onDestroy
            let x = c.lock();

            x.on_commit(true);
            x.recheck_children_recursive();
        }
    }

    /// The popup size.
    pub fn popup_size(&self) -> Vector2D {
        self.last_size.get()
    }

    /// Sends the scale.
    fn send_scale(&self) {
        let pmonitor = self.get_monitor();

        if !pmonitor.valid() {
            return;
        }

        // Walk the whole surface tree, not just the popup's root surface: a popup
        // can wrap its content in subsurfaces (e.g. Firefox/GTK render the popup
        // content in a wp_viewport'd subsurface). Scaling only the root leaves
        // those subsurfaces at the default 1.0 fractional scale, so under
        // fractional scaling the content renders at the wrong size and the input
        // geometry desyncs from the visible geometry. Mirrors the window's `send_scale`.
        self.wl_surface()
            .resource()
            .breadthfirst(&mut |s, _offset| {
                let psurface = WlSurface::from_resource(s);

                if !psurface.valid() {
                    return;
                }

                psurface.send_scale(pmonitor.scale.get());
            });
    }

    /// The bf helper.
    fn bf_helper(nodes: &[Sp<Popup>], f: &mut dyn FnMut(Sp<Popup>)) {
        for n in nodes {
            f(n.clone());
        }

        let mut nodes2: Vec<Sp<Popup>> = Vec::new();

        for n in nodes {
            if !n.valid() {
                continue;
            }

            for c in n.children.snapshot() {
                if nodes2.is_empty() {
                    nodes2.reserve(nodes.len() * 2);
                }

                nodes2.push(c.self_.lock());
            }
        }

        if !nodes2.is_empty() {
            Popup::bf_helper(&nodes2, f);
        }
    }

    /// Will also loop over this node.
    pub fn breadthfirst(&self, f: &mut dyn FnMut(Sp<Popup>)) {
        if !self.self_.valid() {
            return;
        }

        let popups = [self.self_.lock()];
        Popup::bf_helper(&popups, f);
    }

    /// The popup head.
    pub fn popup_head(&self) -> Sp<Popup> {
        let mut head = self.self_.lock();
        while head.valid() && head.parent.valid() {
            let next = head.parent.lock();
            head = next;
        }

        head
    }

    /// The popup tree extents.
    pub fn popup_tree_extents(&self) -> CBox {
        let head = self.popup_head();
        if !head.valid() {
            return CBox::default();
        }

        if !head.cache.borrow().tree_extents_cache_dirty {
            return head.cache.borrow().cached_tree_extents;
        }

        {
            let mut cache = head.cache.borrow_mut();
            cache.tree_extents_cache_dirty = false;
            cache.cached_tree_extents = CBox::default();
        }

        let mut popups: Vec<Sp<Popup>> = vec![head.clone()];

        let mut found = false;
        let mut min_x = 0.0f64;
        let mut min_y = 0.0f64;
        let mut max_x = 0.0f64;
        let mut max_y = 0.0f64;

        let mut i = 0;
        while i < popups.len() {
            let popup = popups[i].clone();
            i += 1;
            if !popup.valid() {
                continue;
            }

            // a popup whose surface has been destroyed but the popup backend has not yet emitted destroy
            let backend = popup.backend.get();
            if backend.valid() && !IPopupBackend::valid(&*backend) {
                continue;
            }

            let wl_surface = popup.wl_surface();
            if wl_surface.valid() && wl_surface.resource().valid() {
                let surf =
                    CBox::from_pos_size(popup.coords_relative_to_parent(), popup.popup_size());

                if !found {
                    found = true;
                    min_x = surf.x;
                    min_y = surf.y;
                    max_x = surf.x + surf.w;
                    max_y = surf.y + surf.h;
                } else {
                    min_x = min_x.min(surf.x);
                    min_y = min_y.min(surf.y);
                    max_x = max_x.max(surf.x + surf.w);
                    max_y = max_y.max(surf.y + surf.h);
                }
            }

            for c in popup.children.snapshot() {
                popups.push(c.self_.lock());
            }
        }

        if !found {
            return head.cache.borrow().cached_tree_extents;
        }

        let extents = CBox::new(
            min_x,
            min_y,
            (max_x - min_x).max(0.0),
            (max_y - min_y).max(0.0),
        );
        head.cache.borrow_mut().cached_tree_extents = extents;

        extents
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
        let head = self.popup_head();
        if !head.valid() {
            return 0;
        }

        {
            let cache = head.cache.borrow();
            let cache_dirty = if only_mapped {
                cache.tree_mapped_popup_count_cache_dirty
            } else {
                cache.tree_popup_count_cache_dirty
            };
            if !cache_dirty {
                return if only_mapped {
                    cache.cached_tree_mapped_popup_count
                } else {
                    cache.cached_tree_popup_count
                };
            }
        }

        let mut count = 0usize;

        let mut popups: Vec<Sp<Popup>> = vec![head.clone()];

        let mut i = 0;
        while i < popups.len() {
            let popup = popups[i].clone();
            i += 1;
            if !popup.valid() {
                continue;
            }

            for c in popup.children.snapshot() {
                if !c.valid() {
                    continue;
                }

                let mapped = c.mapped();
                popups.push(c);
                if !only_mapped || mapped {
                    count += 1;
                }
            }
        }

        let mut cache = head.cache.borrow_mut();
        if only_mapped {
            cache.tree_mapped_popup_count_cache_dirty = false;
            cache.cached_tree_mapped_popup_count = count;
        } else {
            cache.tree_popup_count_cache_dirty = false;
            cache.cached_tree_popup_count = count;
        }

        count
    }

    /// The at.
    pub fn at(&self, global_coords: Vector2D, allows_input: bool) -> Sp<Popup> {
        let mut popups: Vec<Sp<Popup>> = vec![self.self_.lock()];

        let mut i = 0;
        while i < popups.len() {
            let popup = popups[i].clone();
            i += 1;
            if !popup.valid() {
                continue;
            }

            for c in popup.children.snapshot() {
                popups.push(c.self_.lock());
            }
        }

        for p in popups.iter().rev() {
            if !p.valid() {
                continue;
            }

            let backend = p.backend.get();
            if !backend.valid() || !p.mapped_.get() {
                continue;
            }

            if !allows_input {
                let hassurface = IPopupBackend::valid(&*backend);

                let offset = if hassurface {
                    backend.surface_geometry().pos()
                } else {
                    Vector2D::default()
                };
                let mut size = if hassurface {
                    backend.surface_geometry().size()
                } else {
                    p.popup_size()
                };

                if size == Vector2D::default() {
                    size = p.popup_size();
                }

                let b = CBox::from_pos_size(p.coords_global() + offset, size);
                if b.contains_point(&global_coords) {
                    return p.clone();
                }
            } else {
                let mut region = p
                    .wl_surface()
                    .resource()
                    .current
                    .borrow()
                    .effective_input_region();
                region.translate(&p.coords_global());
                if region.contains_point(&global_coords) {
                    return p.clone();
                }
            }
        }

        Sp::null()
    }

    /// The inert.
    pub fn inert(&self) -> bool {
        self.inert_.get()
    }

    /// The monitor.
    pub fn get_monitor(&self) -> MonitorSp {
        if !self.window_owner.expired() {
            return self.window_owner.pin().monitor.lock();
        }
        if !self.layer_owner.expired() {
            return self.layer_owner.pin().monitor.lock();
        }
        Sp::null()
    }

    /// Whether it should blur.
    pub fn should_blur(&self) -> bool {
        thread_local! {
            static PBLURPOPUPS: ConfigValue<i64> = ConfigValue::new("decoration:blur:popups");
            static PBLUR: ConfigValue<i64> = ConfigValue::new("decoration:blur:enabled");
        }

        PBLURPOPUPS.with(|p| p.get()) != 0 && PBLUR.with(|p| p.get()) != 0
    }

    /// The children (read by the tests).
    pub fn children(&self) -> Vec<Sp<Popup>> {
        self.children.snapshot()
    }

    /// The parent.
    pub fn parent(&self) -> Sp<Popup> {
        self.parent.lock()
    }

    /// The backend.
    pub fn backend(&self) -> Sp<dyn IPopupBackend> {
        self.backend.get()
    }
}

// The modules of src/desktop/view/popup/ (fleet Desktop: a directory beside this file).
pub mod popup_backend;
pub mod wayland_popup_backend;
