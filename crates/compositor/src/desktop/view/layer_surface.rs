// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit views; docs/DESKTOP.md.
//
// The layer flags and their mask `LayerFlags` are one bit-set newtype whose constants are the enum's values.
// The constructor hands the surface to its listeners and to its animation controller: layer surfaces are built with `make_shared_cyclic`.
// The rule applicator is assigned in `create`, after the layer surface is shared: `Mut<Up<..>>`.
// The renderer is reached through `try_pin` (none is installed in tests): damage and snapshots go through it (no damage, a null snapshot without it); `arrange_layers_for_monitor` is the free function of render/renderer.rs, which needs no renderer (the layer arrangement and exclusive zones are desktop logic).
// The event socket goes through `try_pin`: the compositor creates the socket at startup, and code that runs without one (tests) posts nothing.
// List lookups compare the layer surface and the monitor: `LayerSurface::same_layer`.
// `valid`, `valid_ref`, `valid_mapped` and `valid_mapped_ref` check a strong or weak reference.

use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};
use std::rc::Rc;

use hyperwm_protocols::wlr_layer_shell_unstable_v1 as layer_shell;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared_cyclic, make_unique,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::animation::animation_manager as animation;
use crate::animation::controller::view_animation_controller::IViewAnimationController;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{LayerSurfaceSp, LayerSurfaceWp, MonitorSp, MonitorWp, ViewSp};
use crate::desktop::rule::layer_rule::layer_rule_applicator::LayerRuleApplicator;
use crate::desktop::rule::rule::RULE_PROP_ALL;
use crate::desktop::state::fading_out_state::fading_out_state;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::layer_fadeout::LayerFadeout;
use crate::desktop::state::layer_state::layer_state;
use crate::desktop::types::multi_animated_variable::MultiAVarContainer;
use crate::desktop::view::animation_controllers::layer_surface_animation_controller::LayerSurfaceAnimationController;
use crate::desktop::view::focusable::focusable::{FocusableBase, IFocusable};
use crate::desktop::view::popup::Popup;
use crate::desktop::view::popup::wayland_popup_backend::make_wayland_popup_backend;
use crate::desktop::view::subsurface::Subsurface;
use crate::desktop::view::surface_tree::popup_owner::{IPopupOwner, PopupOwner};
use crate::desktop::view::surface_tree::subsurface_owner::{ISubsurfaceOwner, SubsurfaceOwner};
use crate::desktop::view::types::alpha_modifiable::{AlphaModifiableProp, IAlphaModifiable};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable_animated::GeometricMovableAnimated;
use crate::desktop::view::view::{IView, ViewBase, ViewType};
use crate::desktop::view::wl_surface::WlSurface;
use crate::event::event_bus::bus;
use crate::helpers::animated_variable::AVarDamagePolicy;
use crate::ipc::s2::s2::{self as socket2, Event as S2Event};
use crate::log;
use crate::macros::MONITOR_INVALID;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::layer_shell::{LayerShellCommittedState, LayerShellResource};
use crate::render::renderer::{G_RENDERER, arrange_layers_for_monitor};
use crate::shared_defs::MonitorId;
use crate::state::monitor_state::{monitor_state, monitor_state_if_alive};
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The layer alpha.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum LayerAlpha {
    #[default]
    Fade = 0,
    Last,
}

/// The layer flags as the mask `LayerFlags`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LayerFlags(pub u8);

impl LayerFlags {
    pub const NONE: LayerFlags = LayerFlags(0);
    pub const DEAD: LayerFlags = LayerFlags(1 << 0);
    /// is the layer present, or allowed to be, above fullscreen (FSMODE_FULLSCREEN) window
    pub const ABOVE_FULLSCREEN: LayerFlags = LayerFlags(1 << 1);

    /// Whether any bit is set.
    pub fn any(self) -> bool {
        self.0 != 0
    }
}

impl BitOr for LayerFlags {
    type Output = LayerFlags;
    fn bitor(self, rhs: LayerFlags) -> LayerFlags {
        LayerFlags(self.0 | rhs.0)
    }
}

impl BitAnd for LayerFlags {
    type Output = LayerFlags;
    fn bitand(self, rhs: LayerFlags) -> LayerFlags {
        LayerFlags(self.0 & rhs.0)
    }
}

impl BitOrAssign for LayerFlags {
    fn bitor_assign(&mut self, rhs: LayerFlags) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for LayerFlags {
    fn bitand_assign(&mut self, rhs: LayerFlags) {
        self.0 &= rhs.0;
    }
}

impl Not for LayerFlags {
    type Output = LayerFlags;
    fn not(self) -> LayerFlags {
        LayerFlags(!self.0)
    }
}

/// The listeners of the layer surface.
#[derive(Default)]
pub struct LayerSurfaceListeners {
    pub destroy: ListenerHandle,
    pub map: ListenerHandle,
    pub unmap: ListenerHandle,
    pub commit: ListenerHandle,
    pub new_popup: ListenerHandle,
}

/// The layer surface.
pub struct LayerSurface {
    /// The embedded `IView`.
    view: ViewBase,
    /// The embedded `IFocusable`.
    focusable: FocusableBase,
    /// The embedded geometric movable animated part.
    pub geometric: GeometricMovableAnimated,
    /// The embedded popup owner.
    popup_owner: PopupOwner,
    /// The embedded subsurface owner.
    subsurface_owner: SubsurfaceOwner,
    /// The layer surface.
    pub layer_surface: Mut<Wp<LayerShellResource>>,
    /// The flags.
    pub flags: Mut<LayerFlags>,
    /// The keyboard interactivity (an `i32`: the header providing the enum type cannot be imported here).
    pub keyboard_interactivity: Mut<i32>,
    /// The layer.
    pub layer: Mut<u32>,
    /// The monitor.
    pub monitor: Mut<MonitorWp>,
    /// The rule applicator.
    pub rule_applicator: Mut<Up<LayerRuleApplicator>>,
    /// The self.
    pub self_: Mut<LayerSurfaceWp>,
    /// The animation controller.
    pub animation_controller: LayerSurfaceAnimationController,
    /// The geometry.
    pub geometry: Mut<CBox>,
    /// The position.
    pub position: Mut<Vector2D>,
    /// The namespace.
    pub namespace: Mut<String>,
    /// The mapped.
    mapped_: Mut<bool>,
    /// The listeners.
    listeners: Mut<LayerSurfaceListeners>,
    /// Fade in/out.
    alpha_: MultiAVarContainer<f32, u8>,
}

impl Object for LayerSurface {
    /// Cleans up when it is dropped, then the view's destruction follows.
    fn destructor(&self) {
        if self.view.wl_surface.valid() {
            self.view.wl_surface.unassign();
        }

        // the monitor state is destroyed before the renderer during compositor cleanup,
        // and render pass elements can keep this object alive until the renderer dies
        let state = monitor_state_if_alive();
        if state.valid() {
            for mon in state.all_monitors() {
                for lsl in &mon.layer_surface_layers {
                    lsl.erase_if(|ls| ls.expired() || ls.points_to(self));
                }
            }
        }

        // Destruction order: the subsurface owner and the popup owner drop their heads before the view's destroy event is emitted.
        self.subsurface_owner.reset_subsurface_head();
        self.popup_owner.reset_popup_head();

        self.view.view_base_destructor();
    }
}

crate::impl_geometric_movable_animated!(LayerSurface, geometric);

impl IFocusable for LayerSurface {
    fn focusable_base(&self) -> &FocusableBase {
        &self.focusable
    }

    /// Focuses the available.
    fn focus_available(&self) -> bool {
        true
    }
}

impl IView for LayerSurface {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }

    /// The type .
    fn type_(&self) -> ViewType {
        ViewType::LayerSurface
    }

    /// The mapped.
    fn mapped(&self) -> bool {
        self.mapped_.get()
            && self
                .layer_surface
                .try_pin()
                .is_some_and(|ls| ls.mapped.get())
            && self.view.wl_surface.valid()
            && self.view.wl_surface.resource().valid()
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
        false
    }
}

impl IAlphaModifiable for LayerSurface {
    /// The alpha.
    fn alpha(&self) -> &MultiAVarContainer<f32, u8> {
        &self.alpha_
    }

    /// The alpha generic to key.
    fn alpha_generic_to_key(&self, p: AlphaModifiableProp) -> Option<u8> {
        match p {
            AlphaModifiableProp::Fade => Some(LayerAlpha::Fade as u8),

            // this is here to suppress the warning
            AlphaModifiableProp::Last => None,
        }
    }
}

impl IPopupOwner for LayerSurface {
    fn popup_owner(&self) -> &PopupOwner {
        &self.popup_owner
    }
}

impl ISubsurfaceOwner for LayerSurface {
    fn subsurface_owner(&self) -> &SubsurfaceOwner {
        &self.subsurface_owner
    }
}

hyperwm_utils::impl_castable!(
    LayerSurface: dyn IView,
    dyn IFocusable,
    dyn IGeometric,
    dyn crate::desktop::view::types::geometric_movable::IGeometricMovable,
    dyn IAlphaModifiable,
    dyn IPopupOwner,
    dyn ISubsurfaceOwner
);

/// Damages a box while a renderer exists.
fn damage_box(box_: &CBox) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_box(box_);
    }
}

/// Posts an event on the event socket while the socket exists.
fn post_event(event: &str, data: String) {
    if let Some(sock) = socket2::sock().try_pin() {
        sock.post_event(S2Event {
            event: event.to_string(),
            data,
        });
    }
}

/// The clamp layer.
fn clamp_layer(layer: u32) -> u32 {
    layer.clamp(
        layer_shell::ZwlrLayerShellV1Layer::BACKGROUND.0,
        layer_shell::ZwlrLayerShellV1Layer::OVERLAY.0,
    )
}

impl LayerSurface {
    /// Creates the layer surface.
    fn new(this: &Wp<LayerSurface>, resource: Sp<LayerShellResource>) -> LayerSurface {
        let s = LayerSurface {
            view: ViewBase::new(WlSurface::create()),
            focusable: FocusableBase::new(),
            geometric: GeometricMovableAnimated::new(),
            popup_owner: PopupOwner::new(),
            subsurface_owner: SubsurfaceOwner::new(),
            layer_surface: Mut::new(resource.downgrade()),
            flags: Mut::new(LayerFlags::NONE),
            keyboard_interactivity: Mut::new(0),
            layer: Mut::new(0),
            monitor: Mut::new(Wp::null()),
            rule_applicator: Mut::new(Up::null()),
            self_: Mut::new(Wp::null()),
            animation_controller: LayerSurfaceAnimationController::new(this.clone()),
            geometry: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            position: Mut::new(Vector2D::default()),
            namespace: Mut::new(String::new()),
            mapped_: Mut::new(false),
            listeners: Mut::new(LayerSurfaceListeners::default()),
            alpha_: MultiAVarContainer::new(LayerAlpha::Last as usize),
        };

        let mut l = LayerSurfaceListeners::default();
        let t = this.clone();
        l.commit = resource.events.commit.listen(move |_| t.pin().on_commit());
        let t = this.clone();
        l.map = resource.events.map.listen(move |_| t.pin().on_map());
        let t = this.clone();
        l.unmap = resource.events.unmap.listen(move |_| t.pin().on_unmap());
        let t = this.clone();
        l.destroy = resource
            .events
            .destroy
            .listen(move |_| t.pin().on_destroy());
        let t = this.clone();
        l.new_popup = resource.events.new_popup.listen(move |resource| {
            let this = t.pin();
            let head = this.popup_head();
            if head.valid() {
                head.on_new_popup(make_wayland_popup_backend(resource.clone()));
            }
        });
        s.listeners.set(l);

        s
    }

    /// Creates the layer surface.
    pub fn create(resource: Sp<LayerShellResource>) -> LayerSurfaceSp {
        let p_ls: LayerSurfaceSp =
            make_shared_cyclic(|this| LayerSurface::new(this, resource.clone()));

        let monitor_name = resource.monitor.get();
        // HyperWM: the layer surfaces of a kiosk program go to its kiosk output, whichever output they name (docs/KIOSK.md section 3)
        let kiosk_monitor = resource
            .surface
            .lock()
            .client()
            .and_then(|client| crate::kiosk::kiosk_manager::kiosk_output_of_client(&client));
        let mut p_monitor = if let Some(kiosk_monitor) = kiosk_monitor {
            kiosk_monitor
        } else if monitor_name.is_empty() {
            focus_state().monitor()
        } else {
            monitor_state().query().name(&monitor_name).run()
        };

        p_ls.view
            .wl_surface
            .assign_with_owner(resource.surface.lock(), upcast!(p_ls.clone(), dyn IView));

        p_ls.rule_applicator
            .set(make_unique(LayerRuleApplicator::new(p_ls.clone())));
        p_ls.self_.set(p_ls.downgrade());
        p_ls.namespace.set(resource.layer_namespace.get());
        p_ls.layer
            .set(clamp_layer(resource.current.borrow().layer.0));
        p_ls.popup_owner
            .set_popup_head(Popup::create_layer(p_ls.clone()));
        p_ls.subsurface_owner
            .set_subsurface_head(Subsurface::create_layer(p_ls.clone()));

        let mgr = animation::mgr().pin();
        let tree = animation_tree().pin();
        mgr.create_animation_layer(
            &0.0f32,
            p_ls.alpha_.get(LayerAlpha::Fade as u8),
            tree.get_animation_property_config("fadeLayersIn"),
            p_ls.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_layer(
            &Vector2D::new(0.0, 0.0),
            p_ls.geometric.position_animation(),
            tree.get_animation_property_config("layersIn"),
            p_ls.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_layer(
            &Vector2D::new(0.0, 0.0),
            p_ls.geometric.size_animation(),
            tree.get_animation_property_config("layersIn"),
            p_ls.clone(),
            AVarDamagePolicy::Entire,
        );
        drop(tree);
        drop(mgr);

        p_ls.register_callbacks();

        p_ls.view
            .init_view(upcast!(p_ls.downgrade(), dyn IView), ViewType::LayerSurface);

        if !p_monitor.valid() {
            log!(
                Debug,
                "LayerSurface {:x} (namespace {} layer {}) created on NO MONITOR ?!",
                resource.addr(),
                resource.layer_namespace.get(),
                p_ls.layer.get() as i32
            );

            return p_ls;
        }

        if p_monitor.mirror_of.valid() {
            p_monitor = monitor_state().monitors()[0].clone();
        }

        p_ls.monitor.set(p_monitor.downgrade());
        p_monitor.layer_surface_layers[resource.current.borrow().layer.0 as usize]
            .push(p_ls.downgrade());

        log!(
            Debug,
            "LayerSurface {:x} (namespace {} layer {}) created on monitor {}",
            resource.addr(),
            resource.layer_namespace.get(),
            p_ls.layer.get() as i32,
            p_monitor.name.get()
        );

        p_ls
    }

    /// The from view.
    pub fn from_view(v: ViewSp) -> LayerSurfaceSp {
        if !v.valid() || v.type_() != ViewType::LayerSurface {
            return Sp::null();
        }
        dynamic_pointer_cast::<LayerSurface, _>(&v)
    }

    /// Registers the callbacks.
    fn register_callbacks(&self) {
        let this = self.self_.get();
        self.alpha_
            .get(LayerAlpha::Fade as u8)
            .pin()
            .set_update_callback(Rc::new(move |_| {
                let Some(this) = this.try_pin() else {
                    return;
                };
                if this
                    .rule_applicator
                    .pin()
                    .dim_around()
                    .borrow()
                    .value_or_default()
                    && this.monitor.valid()
                    && let Some(renderer) = G_RENDERER.try_pin()
                {
                    renderer.damage_monitor(&this.monitor.lock());
                }
            }));
    }

    /// Handles the destruction of the object.
    pub fn on_destroy(&self) {
        log!(
            Debug,
            "LayerSurface {:x} destroyed",
            self.layer_surface.get().addr()
        );

        let self_ = self.self_.lock();
        let pmonitor = self.monitor.lock();

        if !pmonitor.valid() {
            log!(
                Warn,
                "Layersurface destroyed on an invalid monitor (removed?)"
            );
        }

        if self.mapped_.get() {
            log!(
                Debug,
                "Forcing an unmap of a LS that did a straight destroy!"
            );
            self.on_unmap();
        }

        self.popup_owner.reset_popup_head();
        self.subsurface_owner.reset_subsurface_head();

        self.flags.borrow_mut().0 |= LayerFlags::DEAD.0;

        // rearrange to fix the reserved areas
        if pmonitor.valid() {
            arrange_layers_for_monitor(pmonitor.id.get());
            pmonitor.scheduled_recalc.set(true);

            // and damage
            let geometry = self.geometry.get();
            let mpos = pmonitor.position.get();
            let geom_fixed = CBox::new(
                geometry.x + mpos.x,
                geometry.y + mpos.y,
                geometry.w,
                geometry.h,
            );
            damage_box(&geom_fixed);
        }

        self.layer_surface.reset();
        if self.view.wl_surface.valid() {
            self.view.wl_surface.unassign();
        }

        let listeners = std::mem::take(&mut *self.listeners.borrow_mut());
        drop(listeners);

        layer_state().remove_safe(&self_);
    }

    /// Monitor only recognises a window as FS if it is FSMODE_FULLSCREEN so that's guaranteed here.
    pub fn is_hidden_by_fullscreen(&self, monitor: &MonitorSp) -> bool {
        self.layer.get() == layer_shell::ZwlrLayerShellV1Layer::TOP.0
            && !(self.flags.get() & LayerFlags::ABOVE_FULLSCREEN).any()
            && fullscreen_controller().has_fullscreen_monitor(monitor, true)
    }

    /// Sets or clears `LAYER_FLAG_ABOVE_FULLSCREEN` from the layer and
    /// `layers:allow_new_top_layers_over_existing_fullscreen` (the block shared by the map and the commit).
    fn update_above_fullscreen_flag(&self) {
        thread_local! {
            static PALLOWNEWTOPOVERFULLSCREEN: ConfigValue<i64> =
                ConfigValue::new("layers:allow_new_top_layers_over_existing_fullscreen");
        }

        // if PALLOWNEWTOPOVERFULLSCREEN = true: guard against making top layer elements, like bars, visible ontop of fullscreen
        // Monitor only recognises a window as FS if it is FSMODE_FULLSCREEN so that's guaranteed here
        let layer = self.layer.get();
        if (layer >= layer_shell::ZwlrLayerShellV1Layer::OVERLAY.0)
            || (layer == layer_shell::ZwlrLayerShellV1Layer::TOP.0
                && PALLOWNEWTOPOVERFULLSCREEN.with(|p| p.get()) != 0)
        {
            *self.flags.borrow_mut() |= LayerFlags::ABOVE_FULLSCREEN;
        } else {
            *self.flags.borrow_mut() &= !LayerFlags::ABOVE_FULLSCREEN;
        }
    }

    /// Handles the view being mapped.
    pub fn on_map(&self) {
        log!(
            Debug,
            "LayerSurface {:x} mapped",
            self.layer_surface.get().addr()
        );

        let layer_surface = self.layer_surface.pin();

        self.mapped_.set(true);
        self.keyboard_interactivity
            .set(layer_surface.current.borrow().keyboard_interactivity.0 as i32);

        self.rule_applicator.pin().properties_changed(RULE_PROP_ALL);

        layer_surface.surface.pin().map();

        // fix if it changed its mon
        let pmonitor = self.monitor.lock();

        if !pmonitor.valid() {
            return;
        }

        self.update_above_fullscreen_flag();

        pmonitor.scheduled_recalc.set(true);

        arrange_layers_for_monitor(pmonitor.id.get());

        self.view.wl_surface.resource().enter(pmonitor.self_.lock());

        let keyboard_exclusive = layer_surface.current.borrow().keyboard_interactivity
            == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE;

        if keyboard_exclusive {
            G_INPUT_MANAGER
                .pin()
                .exclusive_keyboard_lses
                .push(self.self_.get());
        }

        let grabs_keyboard = keyboard_exclusive
            || (layer_surface.current.borrow().keyboard_interactivity
                != layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
                // don't focus if constrained
                && (G_SEAT_MANAGER.pin().mouse.expired() || !G_INPUT_MANAGER.pin().is_constrained()));

        if grabs_keyboard {
            // TODO: use the new superb really very cool grab
            let seat_grab = G_SEAT_MANAGER.pin().seat_grab.get();
            if seat_grab.valid() && !seat_grab.accepts(self.view.wl_surface.resource()) {
                G_SEAT_MANAGER.pin().set_grab(Sp::null());
            }

            self.take_keyboard_focus();
        }

        // update pointer focus
        G_INPUT_MANAGER.pin().refocus_pointer();

        let geometry = self.geometry.get();
        self.position.set(Vector2D::new(geometry.x, geometry.y));

        let mpos = pmonitor.position.get();
        let geom_fixed = CBox::new(
            geometry.x + mpos.x,
            geometry.y + mpos.y,
            geometry.w,
            geometry.h,
        );
        damage_box(&geom_fixed);

        let tree = animation_tree().pin();
        self.geometric
            .position_animation()
            .pin()
            .set_config(tree.get_animation_property_config("layersIn"));
        self.geometric
            .size_animation()
            .pin()
            .set_config(tree.get_animation_property_config("layersIn"));
        self.alpha_
            .get(LayerAlpha::Fade as u8)
            .pin()
            .set_config(tree.get_animation_property_config("fadeLayersIn"));
        drop(tree);

        // Only top layers should be hidden by a fullscreen window.
        if !self.is_hidden_by_fullscreen(&pmonitor) {
            self.animation_controller
                .apply(&self.animation_controller.animate_in());
        }

        post_event("openlayer", self.namespace.get());
        bus().events.layer.opened.emit(self.self_.lock());

        self.update_surface_scale_transform_details();
    }

    /// Handles the view being unmapped.
    pub fn on_unmap(&self) {
        log!(
            Debug,
            "LayerSurface {:x} unmapped",
            self.layer_surface.get().addr()
        );

        post_event("closelayer", self.layer_surface.pin().layer_namespace.get());
        bus().events.layer.closed.emit(self.self_.lock());

        let self_ref = self.self_.get();
        G_INPUT_MANAGER
            .pin()
            .exclusive_keyboard_lses
            .erase_if(|other| !other.valid() || *other == self_ref);

        if !self.monitor.valid() {
            log!(
                Warn,
                "Layersurface unmapping on invalid monitor (removed?) ignoring."
            );

            self.mapped_.set(false);
            if let Some(ls) = self.layer_surface.try_pin()
                && let Some(surface) = ls.surface.try_pin()
            {
                surface.unmap();
            }

            return;
        }

        // end any pending animations so that snapshot has right dimensions
        use hyperwm_utils::animation::IBaseAnimatedVariable;
        self.geometric.position_animation().pin().warp(true, true);
        self.geometric.size_animation().pin().warp(true, true);

        // make a snapshot and start fade
        let snapshot = if !self
            .rule_applicator
            .pin()
            .noanim()
            .borrow()
            .value_or_default()
        {
            G_RENDERER
                .try_pin()
                .map(|r| r.make_snapshot_fb_layer(self.self_.lock()))
                .unwrap_or_default()
        } else {
            Sp::null()
        };
        let sourcealpha = self.alpha_.get_total();

        // FIXME: this shouldn't be needed but it is because style is decided by the fuckin anim from this
        let tree = animation_tree().pin();
        self.geometric
            .position_animation()
            .pin()
            .set_config(tree.get_animation_property_config("layersOut"));
        self.geometric
            .size_animation()
            .pin()
            .set_config(tree.get_animation_property_config("layersOut"));
        self.alpha_
            .get(LayerAlpha::Fade as u8)
            .pin()
            .set_config(tree.get_animation_property_config("fadeLayersOut"));
        drop(tree);

        fading_out_state().add(upcast!(
            LayerFadeout::create(&self.self_.lock(), snapshot, sourcealpha),
            dyn crate::desktop::state::fadeout::IFadeout
        ));

        self.mapped_.set(false);
        if let Some(ls) = self.layer_surface.try_pin()
            && let Some(surface) = ls.surface.try_pin()
        {
            surface.unmap();
        }

        let pmonitor = self.monitor.lock();

        let resource = self.view.wl_surface.resource();
        let (keyboard_focus, pointer_focus) = {
            let seat = G_SEAT_MANAGER.pin();
            let state = seat.state.borrow();
            (state.keyboard_focus.clone(), state.pointer_focus.clone())
        };
        let waslastfocus = keyboard_focus == resource || pointer_focus == resource;

        if !pmonitor.valid() {
            return;
        }

        // refocus if needed
        //                                vvvvvvvvvvvvv if there is a last focus and the last focus is not keyboard focusable, fallback to window
        let focused = focus_state().surface();
        if waslastfocus
            || (focused.valid()
                && focused.desktop_surface.valid()
                && !focused.desktop_surface.pin().keyboard_focusable())
        {
            if !G_INPUT_MANAGER.pin().refocus_last_window(pmonitor.clone()) {
                G_INPUT_MANAGER.pin().refocus(None);
            }
        } else if focused.valid() && focused != resource {
            G_SEAT_MANAGER.pin().set_keyboard_focus(focused);
        }

        let geometry = self.geometry.get();
        let mpos = pmonitor.position.get();
        let geom_fixed = CBox::new(
            geometry.x + mpos.x,
            geometry.y + mpos.y,
            geometry.w,
            geometry.h,
        );
        damage_box(&geom_fixed);

        let surface_size = self.layer_surface.pin().surface.pin().current.borrow().size;
        let geom_fixed = CBox::new(
            geometry.x + (mpos.x as i32) as f64,
            geometry.y + (mpos.y as i32) as f64,
            (surface_size.x as i32) as f64,
            (surface_size.y as i32) as f64,
        );
        damage_box(&geom_fixed);

        G_INPUT_MANAGER.pin().simulate_mouse_movement();

        arrange_layers_for_monitor(pmonitor.id.get());
    }

    /// Handles a commit of the surface.
    pub fn on_commit(&self) {
        let Some(layer_surface) = self.layer_surface.try_pin() else {
            return;
        };

        if !self.mapped_.get() {
            // we're re-mapping if this is the case
            if let Some(surface) = layer_surface.surface.try_pin()
                && !surface.current.borrow().texture.valid()
            {
                self.geometry.set(CBox::default());
                arrange_layers_for_monitor(self.monitor_id());
            }

            return;
        }

        let pmonitor = self.monitor.lock();

        if !pmonitor.valid() {
            return;
        }

        let layer = self.layer.get();
        if layer == layer_shell::ZwlrLayerShellV1Layer::BACKGROUND.0
            || layer == layer_shell::ZwlrLayerShellV1Layer::BOTTOM.0
        {
            pmonitor.blur_fb_dirty.set(true);
        }

        let geometry = self.geometry.get();
        let geom_fixed = CBox::new(geometry.x, geometry.y, geometry.w, geometry.h);
        damage_box(&geom_fixed);

        let committed = layer_surface.current.borrow().committed;
        if committed != 0 {
            let current_layer = layer_surface.current.borrow().layer.0;
            if committed & (LayerShellCommittedState::LAYER.0 as u32) != 0
                && current_layer != self.layer.get()
            {
                let new_layer = clamp_layer(current_layer);

                let old_layer = self.layer.get() as usize;
                let self_ref = self.self_.get();
                if let Some(idx) =
                    pmonitor.layer_surface_layers[old_layer].position(|it| *it == self_ref)
                {
                    let it = pmonitor.layer_surface_layers[old_layer].at(idx);
                    pmonitor.layer_surface_layers[new_layer as usize].push(it);
                    let removed = pmonitor.layer_surface_layers[old_layer].remove(idx);
                    drop(removed);
                }

                self.layer.set(new_layer);

                self.update_above_fullscreen_flag();

                // if in fullscreen, only top layers that are not allowed above it are hidden.
                self.alpha_.get(LayerAlpha::Fade as u8).pin().assign(
                    if self.is_hidden_by_fullscreen(&pmonitor) {
                        0.0
                    } else {
                        1.0
                    },
                );

                let layer = self.layer.get();
                if layer == layer_shell::ZwlrLayerShellV1Layer::BACKGROUND.0
                    || layer == layer_shell::ZwlrLayerShellV1Layer::BOTTOM.0
                {
                    pmonitor.blur_fb_dirty.set(true); // so that blur is recalc'd
                }

                let pointer_focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.clone();
                if pointer_focus == self.view.wl_surface.resource() {
                    G_INPUT_MANAGER.pin().simulate_mouse_movement();
                }
            }

            arrange_layers_for_monitor(pmonitor.id.get());

            pmonitor.scheduled_recalc.set(true);
        } else {
            let geometry = self.geometry.get();
            self.position.set(Vector2D::new(geometry.x, geometry.y));

            // update geom if it changed
            let surface = layer_surface.surface.pin();
            let current = surface.current.borrow();
            if current.scale == 1 && pmonitor.scale.get() != 1.0 && current.viewport.has_destination
            {
                // fractional scaling. Dirty hack.
                self.geometry.set(CBox::from_pos_size(
                    geometry.pos(),
                    current.viewport.destination,
                ));
            } else {
                // this is because some apps like e.g. rofi-lbonn can't fucking use the protocol correctly.
                self.geometry
                    .set(CBox::from_pos_size(geometry.pos(), current.size));
            }
        }

        let geometry = self.geometry.get();
        let real_position = self.geometric.position_animation();
        if real_position.pin().goal() != geometry.pos() {
            if real_position.pin().is_being_animated() {
                real_position.pin().assign(geometry.pos());
            } else {
                real_position.pin().set_value_and_warp(geometry.pos());
            }
        }
        let real_size = self.geometric.size_animation();
        if real_size.pin().goal() != geometry.size() {
            if real_size.pin().is_being_animated() {
                real_size.pin().assign(geometry.size());
            } else {
                real_size.pin().set_value_and_warp(geometry.size());
            }
        }

        if self.mapped_.get()
            && (committed & (LayerShellCommittedState::KEYBOARD_INTERACTIVITY.0 as u32)) != 0
        {
            let keyboard_focus = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.clone();
            let mut waslastfocus = false;
            layer_surface
                .surface
                .pin()
                .breadthfirst(&mut |surf, _offset| {
                    waslastfocus = waslastfocus || keyboard_focus == surf;
                });
            let head = self.popup_head();
            if !waslastfocus && head.valid() {
                head.breadthfirst(&mut |popup| {
                    let wl_surface = popup.wl_surface();
                    waslastfocus = waslastfocus
                        || (wl_surface.valid() && keyboard_focus == wl_surface.resource());
                });
            }
            let was_keyboard_exclusive = self.keyboard_interactivity.get()
                == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE.0 as i32;
            let current_interactivity = layer_surface.current.borrow().keyboard_interactivity;
            let keyboard_exclusive = current_interactivity
                == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE;

            let self_ref = self.self_.get();
            if !was_keyboard_exclusive && keyboard_exclusive {
                G_INPUT_MANAGER
                    .pin()
                    .exclusive_keyboard_lses
                    .push(self_ref.clone());
            } else if was_keyboard_exclusive && !keyboard_exclusive {
                G_INPUT_MANAGER
                    .pin()
                    .exclusive_keyboard_lses
                    .erase_if(|other| !other.valid() || *other == self_ref);
            }

            // if the surface was focused and interactive but now isn't, refocus
            if waslastfocus
                && current_interactivity
                    == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
            {
                // moveMouseUnified won't focus non interactive layers but it won't unfocus them either,
                // so unfocus the surface here.
                focus_state().raw_surface_focus(Sp::null(), Sp::null());
                G_INPUT_MANAGER
                    .pin()
                    .refocus_last_window(self.monitor.lock());
            } else if waslastfocus
                && was_keyboard_exclusive
                && current_interactivity
                    == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::ON_DEMAND
            {
                G_INPUT_MANAGER.pin().simulate_mouse_movement();
            } else if !was_keyboard_exclusive && keyboard_exclusive {
                // if now exclusive and not previously
                G_SEAT_MANAGER.pin().set_grab(Sp::null());
                self.take_keyboard_focus();
                G_INPUT_MANAGER.pin().simulate_mouse_movement();
            }
        }

        self.keyboard_interactivity
            .set(layer_surface.current.borrow().keyboard_interactivity.0 as i32);

        let position = self.position.get();
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_surface(self.view.wl_surface.resource(), position.x, position.y, 1.0);
        }

        self.update_surface_scale_transform_details();
    }

    /// The take keyboard focus.
    fn take_keyboard_focus(&self) {
        G_INPUT_MANAGER.pin().release_all_mouse_buttons();
        focus_state().raw_surface_focus(self.view.wl_surface.resource(), Sp::null());

        // Release the old pointer focus so native constraints and confine_pointer rules cannot
        // prevent the subsequent mouse movement from hit-testing the layer.
        let resource = self.view.wl_surface.resource();
        let (keyboard_focus, pointer_focus) = {
            let seat = G_SEAT_MANAGER.pin();
            let state = seat.state.borrow();
            (state.keyboard_focus.clone(), state.pointer_focus.clone())
        };
        if keyboard_focus == resource && pointer_focus != resource {
            G_SEAT_MANAGER
                .pin()
                .set_pointer_focus(Sp::null(), &Vector2D::default());
        }
    }

    /// The monitor id.
    pub fn monitor_id(&self) -> MonitorId {
        match self.monitor.try_pin() {
            Some(monitor) => monitor.id.get(),
            None => MONITOR_INVALID,
        }
    }

    /// The pid.
    pub fn get_pid(&self) -> i32 {
        let Some(layer_surface) = self.layer_surface.try_pin() else {
            return -1;
        };
        let Some(surface) = layer_surface.surface.try_pin() else {
            return -1;
        };
        let wrapper = surface.get_resource();
        if !wrapper.valid() || wrapper.resource().is_none() {
            return -1;
        }
        let Some(client) = surface.client() else {
            return -1;
        };

        let (pid, _, _) = client.get_credentials();

        pid
    }

    /// Updates the surface scale transform details.
    pub fn update_surface_scale_transform_details(&self) {
        if !self.mapped() {
            return;
        }

        let pmonitor = self.monitor.lock();

        if !pmonitor.valid() {
            return;
        }

        let surf = self.layer_surface.pin().surface.lock();

        if !surf.valid() {
            return;
        }

        surf.breadthfirst(&mut |s: Sp<WlSurfaceResource>, _offset| {
            let psurface = WlSurface::from_resource(s);

            if !psurface.valid() {
                return;
            }

            psurface.send_scale(pmonitor.scale.get());
            psurface.send_transform(pmonitor.transform.get());
        });
    }

    /// Whether it should blur.
    pub fn should_blur(&self) -> bool {
        thread_local! {
            static PBLUR: ConfigValue<i64> = ConfigValue::new("decoration:blur:enabled");
        }
        if PBLUR.with(|p| p.get()) == 0 {
            return false;
        }

        let surface = self.wl_surface();
        if surface.valid() && surface.has_background_effect.get() {
            return !surface.blur_region.borrow().empty();
        }

        self.rule_applicator
            .pin()
            .blur()
            .borrow()
            .value_or_default()
    }

    /// Whether the two are the same layer: the same layer shell resource on
    /// the same monitor.
    pub fn same_layer(&self, rhs: &LayerSurface) -> bool {
        self.layer_surface.get() == rhs.layer_surface.get()
            && self.monitor.get() == rhs.monitor.get()
    }
}

/// The valid.
pub fn valid(l: &LayerSurfaceSp) -> bool {
    l.valid()
}

/// The valid ref.
pub fn valid_ref(l: &LayerSurfaceWp) -> bool {
    l.valid()
}

/// The valid mapped.
pub fn valid_mapped(l: &LayerSurfaceSp) -> bool {
    if !valid(l) {
        return false;
    }
    l.mapped()
}

/// The valid mapped ref.
pub fn valid_mapped_ref(l: &LayerSurfaceWp) -> bool {
    if !valid_ref(l) {
        return false;
    }
    l.pin().mapped()
}
