// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The window is a `Wp<Window>` to the window that holds this member, valid from the end of the window's construction on.
// `alpha_container()` is the container and `alpha(type)` one alpha; `render_presentation`, `render_presentation_mode` and `render_presentation_for` are the variants of the render presentation; `opaque` and `opaque_for` are the variants of the opacity.
// Decorations are `Sp<dyn IWindowDecoration>`, compared by object identity; the snapshot of the list is a `Vec`.
// `check_input_on_decorations` is the two-argument form; `check_input_on_decorations_data` takes the data.
// The presentable part of the window's workspace is an `Sp<WorkspacePresentable>`, projected with `map_ref` (the workspace embeds its presentable).
// The shadow, border and glow decorations are `Sp`s of the concrete decorations, upcast where they join the list.

use std::any::Any;
use std::rc::Rc;

use hyperwm_utils::math::{CBox, Vector2D, clamp};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared};
use hyperwm_utils::upcast;

use crate::animation::animation_manager;
use crate::animation::controller::view_animation_controller::{
    IViewAnimationController, ViewAnimationContext,
};
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::types::multi_animated_variable::MultiAVarContainer;
use crate::desktop::view::animation_controllers::window_animation_controller::WindowAnimationController;
use crate::desktop::view::surface_tree::popup_owner::IPopupOwner;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::floating_offset::{FloatingOffset, FloatingOffsetSource};
use crate::desktop::view::window::window::{Window, WindowAlpha, WindowState};
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::render::decorations::border_decoration::BorderDecoration;
use crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER;
use crate::render::decorations::drop_shadow_decoration::DropShadowDecoration;
use crate::render::decorations::i_window_decoration::{
    DECORATION_ALLOWS_MOUSE_INPUT, DecorationType, IWindowDecoration,
};
use crate::render::decorations::inner_glow_decoration::InnerGlowDecoration;
use crate::render::scene::scene_selection::SceneMode;
use crate::render::window_render_presentation::{
    WindowPresentationState, WindowRenderPresentation, resolve_window_presentation,
    resolve_window_presentation_mode,
};
use crate::shared_defs::InputType;
use crate::workspace::presentation::workspace_presentable::WorkspacePresentable;

/// Object identity of two decoration pointers (`candidate.get() == decoration`).
fn same_decoration(a: &Sp<dyn IWindowDecoration>, b: &Sp<dyn IWindowDecoration>) -> bool {
    a.addr() == b.addr()
}

/// The window presentation.
pub struct WindowPresentation {
    /// The window.
    window: Wp<Window>,
    /// The window decorations.
    window_decorations: Mut<Vec<Sp<dyn IWindowDecoration>>>,
    /// The decos to remove.
    decos_to_remove: Mut<Vec<Sp<dyn IWindowDecoration>>>,
    /// The shadow decoration.
    shadow_decoration: Mut<Sp<DropShadowDecoration>>,
    /// The border decoration.
    border_decoration: Mut<Sp<BorderDecoration>>,
    /// The glow decoration.
    glow_decoration: Mut<Sp<InnerGlowDecoration>>,
    /// The alpha.
    alpha: MultiAVarContainer<f32, u8>,
    /// The dim percent.
    dim_percent: Mut<AnimVarUp<f32>>,
    /// The not responding tint.
    not_responding_tint: Mut<AnimVarUp<f32>>,
    /// The floating offset.
    floating_offset: Mut<FloatingOffset>,
    /// The monitor moved from.
    monitor_moved_from: Mut<i32>,
    /// The animating in.
    animating_in: Mut<bool>,
    /// The animation controller.
    animation_controller: WindowAnimationController,
}

impl Object for WindowPresentation {}
hyperwm_utils::impl_castable!(WindowPresentation);

impl WindowPresentation {
    /// Creates the window presentation.
    pub fn new(window: Wp<Window>) -> WindowPresentation {
        WindowPresentation {
            window: window.clone(),
            window_decorations: Mut::new(Vec::new()),
            decos_to_remove: Mut::new(Vec::new()),
            shadow_decoration: Mut::new(Sp::null()),
            border_decoration: Mut::new(Sp::null()),
            glow_decoration: Mut::new(Sp::null()),
            alpha: MultiAVarContainer::new(WindowAlpha::Last as usize),
            dim_percent: Mut::new(Up::null()),
            not_responding_tint: Mut::new(Up::null()),
            floating_offset: Mut::new(FloatingOffset::default()),
            monitor_moved_from: Mut::new(-1),
            animating_in: Mut::new(false),
            animation_controller: WindowAnimationController::new(window),
        }
    }

    /// The initialize.
    pub fn initialize(&self) {
        let window = self.window.pin().self_.lock();
        let shadow = make_shared(DropShadowDecoration::new(window.clone()));
        let border = make_shared(BorderDecoration::new(window.clone()));
        let glow = make_shared(InnerGlowDecoration::new(window.clone()));
        self.shadow_decoration.set(shadow.clone());
        self.border_decoration.set(border.clone());
        self.glow_decoration.set(glow.clone());

        self.add_decoration_internal(&upcast!(shadow.clone(), dyn IWindowDecoration));
        self.add_decoration_internal(&upcast!(border.clone(), dyn IWindowDecoration));
        self.add_decoration_internal(&upcast!(glow.clone(), dyn IWindowDecoration));

        border.initialize_animations();

        let mgr = animation_manager::mgr().pin();
        let tree = animation_tree().pin();
        mgr.create_animation_window(
            &1.0,
            self.alpha(WindowAlpha::Fade),
            tree.get_animation_property_config("fadeIn"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_window(
            &1.0,
            self.alpha(WindowAlpha::Active),
            tree.get_animation_property_config("fadeSwitch"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_window(
            &1.0,
            self.alpha(WindowAlpha::Fullscreen),
            tree.get_animation_property_config("fadeIn"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_window(
            &1.0,
            self.alpha(WindowAlpha::Layout),
            tree.get_animation_property_config("fadeSwitch"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        shadow.initialize_animations();
        glow.initialize_animations();
        mgr.create_animation_window(
            &0.0,
            &self.dim_percent,
            tree.get_animation_property_config("fadeDim"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_window(
            &1.0,
            self.alpha(WindowAlpha::MoveToWorkspace),
            tree.get_animation_property_config("fadeOut"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_window(
            &1.0,
            self.alpha(WindowAlpha::MoveFromWorkspace),
            tree.get_animation_property_config("fadeIn"),
            window.clone(),
            AVarDamagePolicy::Entire,
        );
        mgr.create_animation_window(
            &0.0,
            &self.not_responding_tint,
            tree.get_animation_property_config("fade"),
            window,
            AVarDamagePolicy::Entire,
        );
    }

    /// The decorations.
    pub fn decorations(&self) -> Vec<Sp<dyn IWindowDecoration>> {
        self.window_decorations.snapshot()
    }

    /// The contains decoration.
    pub fn contains_decoration(&self, decoration: &Sp<dyn IWindowDecoration>) -> bool {
        self.window_decorations
            .any(|candidate| same_decoration(candidate, decoration))
    }

    /// The decoration.
    pub fn decoration(&self, type_: DecorationType) -> Sp<dyn IWindowDecoration> {
        for candidate in self.window_decorations.snapshot() {
            if candidate.get_decoration_type() == type_ {
                return candidate;
            }
        }

        Sp::null()
    }

    /// Adds the decoration.
    pub fn add_decoration(&self, decoration: Sp<dyn IWindowDecoration>) {
        if !decoration.valid() {
            return;
        }

        self.add_decoration_internal(&decoration);
        decoration.initialize_animations();
        decoration.update_state();
        let window = self.window.pin();
        if window.mapped() {
            decoration.on_window_map();
        }

        if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
            positioner.force_recalc_for(&window.self_.lock());
        }
        self.update_decorations();

        let target = window.layout_target();
        if target.valid() {
            target.recalc();
        }
    }

    /// Adds the decoration internal.
    fn add_decoration_internal(&self, decoration: &Sp<dyn IWindowDecoration>) {
        decoration.set_self(decoration);
        self.window_decorations.push(decoration.clone());
    }

    /// Removes the decoration.
    pub fn remove_decoration(&self, decoration: &Sp<dyn IWindowDecoration>) {
        if !decoration.valid()
            || decoration.addr() == self.shadow_decoration.addr()
            || decoration.addr() == self.border_decoration.addr()
            || decoration.addr() == self.glow_decoration.addr()
        {
            return;
        }

        self.decos_to_remove.push(decoration.clone());
        let window = self.window.pin();
        if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
            positioner.force_recalc_for(&window.self_.lock());
        }
        self.update_decorations();

        let target = window.layout_target();
        if target.valid() {
            target.recalc();
        }
    }

    /// Updates the decorations.
    pub fn update_decorations(&self) {
        for pending in self.decos_to_remove.snapshot() {
            let Some(idx) = self
                .window_decorations
                .position(|decoration| same_decoration(decoration, &pending))
            else {
                continue;
            };

            if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
                positioner.uncache_decoration(&self.window_decorations.at(idx));
            }
            let removed = self.window_decorations.remove(idx);
            drop(removed);
        }

        self.decos_to_remove.clear();

        let window = self.window.pin();
        if !window.mapped() || window.is_hidden() {
            return;
        }

        if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
            positioner.on_window_update(&window.self_.lock());
        }

        for decoration in self.window_decorations.snapshot() {
            if !self.contains_decoration(&decoration) {
                continue;
            }
            decoration.update_window(window.self_.lock());
        }
    }

    /// The uncache decorations.
    pub fn uncache_decorations(&self) {
        let Some(positioner) = G_DECORATION_POSITIONER.try_pin() else {
            return;
        };
        for decoration in self.window_decorations.snapshot() {
            positioner.uncache_decoration(&decoration);
        }
    }

    /// Checks the input on the decorations, without data.
    pub fn check_input_on_decorations(&self, type_: InputType, coordinates: Vector2D) -> bool {
        self.check_input_on_decorations_data(type_, coordinates, None)
    }

    /// Checks the input on decorations data.
    pub fn check_input_on_decorations_data(
        &self,
        type_: InputType,
        coordinates: Vector2D,
        data: Option<Rc<dyn Any>>,
    ) -> bool {
        if type_ != InputType::DragEnd && self.window.pin().has_popup_at(coordinates) {
            return false;
        }

        for decoration in self.window_decorations.snapshot() {
            if !self.contains_decoration(&decoration) {
                continue;
            }
            if decoration.get_decoration_flags() & DECORATION_ALLOWS_MOUSE_INPUT == 0 {
                continue;
            }
            let decoration_box = match G_DECORATION_POSITIONER.try_pin() {
                Some(positioner) => positioner.get_window_decoration_box(&decoration),
                None => CBox::default(),
            };
            if !decoration_box.contains_point(&coordinates) {
                continue;
            }
            if decoration.on_input_on_deco(type_, coordinates, data.clone()) {
                return true;
            }
        }

        false
    }

    /// `alpha()` (the container).
    pub fn alpha_container(&self) -> &MultiAVarContainer<f32, u8> {
        &self.alpha
    }

    /// The alpha.
    pub fn alpha(&self, type_: WindowAlpha) -> &Mut<AnimVarUp<f32>> {
        self.alpha.get(type_ as u8)
    }

    /// The alpha value.
    pub fn alpha_value(&self, type_: WindowAlpha) -> f32 {
        self.alpha(type_).pin().value()
    }

    /// The alpha goal.
    pub fn alpha_goal(&self, type_: WindowAlpha) -> f32 {
        self.alpha(type_).pin().goal()
    }

    /// The alpha total.
    pub fn alpha_total(&self) -> f32 {
        self.alpha.get_total()
    }

    /// The alpha total goal.
    pub fn alpha_total_goal(&self) -> f32 {
        self.alpha.get_total_goal()
    }

    /// The border size of the border decoration.
    pub fn border_size(&self) -> i32 {
        self.border_decoration.pin().border_size()
    }

    /// Invalidates the border size of the border decoration.
    pub fn invalidate_border_size(&self) {
        self.border_decoration.pin().invalidate_border_size();
    }

    /// The opaque.
    pub fn opaque(&self) -> bool {
        self.opaque_for(&self.render_presentation())
    }

    /// The opaque for.
    pub fn opaque_for(&self, presentation: &WindowRenderPresentation) -> bool {
        if self.alpha_value(WindowAlpha::Fade) != 1.0
            || self.alpha_value(WindowAlpha::Fullscreen) != 1.0
            || self.alpha_value(WindowAlpha::Active) != 1.0
        {
            return false;
        }

        let window = self.window.pin();
        let wl_surface = window.wl_surface();
        if wl_surface.small() && !wl_surface.fill_ignore_small.get() {
            return false;
        }

        if presentation.workspace_alpha != 1.0 {
            return false;
        }

        let solitary_resource = window.get_solitary_resource();
        if !solitary_resource.valid() || !solitary_resource.current.borrow().texture.valid() {
            return false;
        }

        if window.backend().is_x11() {
            return solitary_resource
                .current
                .borrow()
                .texture
                .texture_base()
                .opaque
                .get();
        }

        // TODO: this is wrong
        let current = solitary_resource.current.borrow(); // leaf
        let extents = current.opaque.get_extents();
        if extents.w >= current.buffer_size.x && extents.h >= current.buffer_size.y {
            return true;
        }

        current.texture.texture_base().opaque.get()
    }

    /// The render presentation.
    pub fn render_presentation(&self) -> WindowRenderPresentation {
        self.render_presentation_mode(SceneMode::Monitor)
    }

    /// The render presentation mode.
    pub fn render_presentation_mode(&self, mode: SceneMode) -> WindowRenderPresentation {
        let workspace = self.window.pin().workspace.get();
        let presentable = workspace.map_ref(|w| &w.presentable);
        resolve_window_presentation_mode(&self.render_presentation_state(&presentable), mode)
    }

    /// The render presentation for.
    pub fn render_presentation_for(
        &self,
        presentation: &Sp<WorkspacePresentable>,
    ) -> WindowRenderPresentation {
        resolve_window_presentation(&self.render_presentation_state(presentation))
    }

    /// The render presentation state.
    fn render_presentation_state(
        &self,
        presentation: &Sp<WorkspacePresentable>,
    ) -> WindowPresentationState {
        // Decoration geometry can be queried before all window animations are initialized.
        let alpha = |channel: WindowAlpha| {
            if self.alpha(channel).valid() {
                self.alpha_value(channel)
            } else {
                1.0
            }
        };
        let window = self.window.pin();
        let has_presentation = presentation.valid();

        WindowPresentationState {
            workspace_offset: if has_presentation {
                presentation.render_offset.pin().value()
            } else {
                Vector2D::default()
            },
            floating_offset: self.floating_offset(),
            workspace_alpha: if has_presentation {
                presentation.alpha.pin().value()
            } else {
                1.0
            },
            fade: alpha(WindowAlpha::Fade),
            active: alpha(WindowAlpha::Active),
            fullscreen: alpha(WindowAlpha::Fullscreen),
            layout: alpha(WindowAlpha::Layout),
            move_to_workspace: alpha(WindowAlpha::MoveToWorkspace),
            move_from_workspace: alpha(WindowAlpha::MoveFromWorkspace),
            has_workspace_presentation: has_presentation,
            workspace_offset_animating: has_presentation
                && presentation.render_offset.pin().is_being_animated(),
            pinned: (window.state.get() & WindowState::PINNED).any(),
            moving_from_monitor: self.moving_from_monitor(),
            workspace_visible: window.workspace.valid() && window.workspace.pin().visible(),
            alpha_animating: self.alpha.is_being_animated(),
            floating_offset_from_workspace: self.floating_offset_source()
                == FloatingOffsetSource::Workspace,
        }
    }

    /// The rounding.
    pub fn rounding(&self) -> f32 {
        thread_local! {
            static PROUNDING: ConfigValue<i64> = ConfigValue::new("decoration:rounding");
            static PROUNDINGPOWER: ConfigValue<f32> = ConfigValue::new("decoration:rounding_power");
        }

        let window = self.window.pin();
        let rounding_power = window
            .rule_applicator
            .rounding_power()
            .borrow()
            .value_or(PROUNDINGPOWER.with(|v| v.get()));
        // Make perceived roundness consistent.
        (window
            .rule_applicator
            .rounding()
            .borrow()
            .value_or(PROUNDING.with(|v| v.get())) as f64
            * (f64::from(rounding_power) / 2.0)) as f32
    }

    /// The rounding power.
    pub fn rounding_power(&self) -> f32 {
        thread_local! {
            static PROUNDINGPOWER: ConfigValue<f32> = ConfigValue::new("decoration:rounding_power");
        }

        let window = self.window.pin();
        window
            .rule_applicator
            .rounding_power()
            .borrow()
            .value_or(clamp(PROUNDINGPOWER.with(|v| v.get()), 1.0, 10.0))
    }

    /// Checks if the point is hidden under a rounded corner. The point is assumed to be within the real window box; behavior outside it is undefined.
    pub fn is_in_curved_corner(&self, x: f64, y: f64) -> bool {
        let rounding = self.rounding() as i32;
        let roundingpower = self.rounding_power() as i32;
        if self.border_size() >= rounding {
            return false;
        }

        // (x0, y0), (x0, y1), ... are the center point of rounding at each corner
        let window = self.window.pin();
        let position = window.position(GeometricValueType::Current);
        let size = window.size(GeometricValueType::Current);
        let x0 = position.x + f64::from(rounding);
        let y0 = position.y + f64::from(rounding);
        let x1 = position.x + size.x - f64::from(rounding);
        let y1 = position.y + size.y - f64::from(rounding);
        let p = f64::from(roundingpower);
        let r = f64::from(rounding).powf(p);

        if x < x0 && y < y0 {
            return (x0 - x).powf(p) + (y0 - y).powf(p) > r;
        }
        if x > x1 && y < y0 {
            return (x - x1).powf(p) + (y0 - y).powf(p) > r;
        }
        if x < x0 && y > y1 {
            return (x0 - x).powf(p) + (y - y1).powf(p) > r;
        }
        if x > x1 && y > y1 {
            return (x - x1).powf(p) + (y - y1).powf(p) > r;
        }

        false
    }

    /// The visible on monitor.
    pub fn visible_on_monitor(&self, monitor: &MonitorSp) -> bool {
        let window = self.window.pin();
        let mut window_box = CBox::from_pos_size(
            window.position(GeometricValueType::Current),
            window.size(GeometricValueType::Current),
        );

        if window.is_floating() {
            window_box = window.get_full_window_bounding_box();
        }

        !window_box
            .intersection(&CBox::from_pos_size(
                monitor.position.get(),
                monitor.size.get(),
            ))
            .empty()
    }

    /// The dim percent.
    pub fn dim_percent(&self) -> f32 {
        self.dim_percent.pin().value()
    }

    /// Sets the dim percent.
    pub fn set_dim_percent(&self, percent: f32) {
        self.dim_percent.pin().assign(percent);
    }

    /// Warps the dim percent.
    pub fn warp_dim_percent(&self, percent: f32) {
        self.dim_percent.pin().set_value_and_warp(percent);
    }

    /// The not responding tint.
    pub fn not_responding_tint(&self) -> f32 {
        self.not_responding_tint.pin().value()
    }

    /// Sets the not responding.
    pub fn set_not_responding(&self, not_responding: bool) {
        let goal: f32 = if not_responding { 0.2 } else { 0.0 };
        if self.not_responding_tint.pin().goal() != goal {
            self.not_responding_tint.pin().assign(goal);
        }
    }

    /// The floating offset.
    pub fn floating_offset(&self) -> Vector2D {
        self.floating_offset.borrow().value()
    }

    /// The floating offset source.
    pub fn floating_offset_source(&self) -> FloatingOffsetSource {
        self.floating_offset.borrow().source()
    }

    /// Sets the floating offset.
    pub fn set_floating_offset(&self, offset: Vector2D) {
        self.floating_offset
            .borrow_mut()
            .set(offset, FloatingOffsetSource::Window);
    }

    /// Clears the floating offset.
    pub fn clear_floating_offset(&self) {
        self.floating_offset.borrow_mut().clear();
    }

    /// The moving from monitor.
    pub fn moving_from_monitor(&self) -> bool {
        self.monitor_moved_from.get() != -1
    }

    /// Sets the monitor moved from.
    pub fn set_monitor_moved_from(&self, monitor: i32) {
        self.monitor_moved_from.set(monitor);
    }

    /// Resets the monitor moved from.
    pub fn reset_monitor_moved_from(&self) {
        self.monitor_moved_from.set(-1);
    }

    /// The animating in.
    pub fn animating_in(&self) -> bool {
        self.animating_in.get()
    }

    /// Sets the animating in.
    pub fn set_animating_in(&self, animating: bool) {
        self.animating_in.set(animating);
    }

    /// The prepare map.
    pub fn prepare_map(&self) {
        self.alpha(WindowAlpha::Active).pin().reset_all_callbacks();
        self.alpha(WindowAlpha::Fade).pin().reset_all_callbacks();
        self.alpha(WindowAlpha::Fullscreen)
            .pin()
            .reset_all_callbacks();
        self.alpha(WindowAlpha::Layout).pin().reset_all_callbacks();
        self.dim_percent.pin().reset_all_callbacks();
        self.alpha(WindowAlpha::MoveToWorkspace)
            .pin()
            .reset_all_callbacks();
        self.alpha(WindowAlpha::MoveFromWorkspace)
            .pin()
            .reset_all_callbacks();

        self.alpha(WindowAlpha::MoveFromWorkspace)
            .pin()
            .set_value_and_warp(1.0);
        self.alpha(WindowAlpha::MoveToWorkspace)
            .pin()
            .set_value_and_warp(1.0);
    }

    /// The dispatch map.
    pub fn dispatch_map(&self) {
        for decoration in self.window_decorations.snapshot() {
            if !self.contains_decoration(&decoration) {
                continue;
            }
            decoration.on_window_map();
        }
    }

    /// Sets the animations to move.
    pub fn set_animations_to_move(&self) {
        self.window
            .pin()
            .geometric
            .position_animation()
            .pin()
            .set_config(
                animation_tree()
                    .pin()
                    .get_animation_property_config("windowsMove"),
            );
        self.animating_in.set(false);
    }

    /// Handles the workspace anim update.
    pub fn on_workspace_anim_update(&self) {
        let window = self.window.pin();
        if !window.is_floating()
            || (window.state.get() & WindowState::PINNED).any()
            || fullscreen_controller().is_fullscreen(&window.self_.lock())
        {
            self.clear_floating_offset();
            return;
        }

        let workspace = window.workspace.get();
        if !workspace.valid() {
            return;
        }

        let monitor = window.monitor.lock();
        if !monitor.valid() {
            return;
        }

        let mut offset = Vector2D::default();
        let window_box = window.get_full_window_bounding_box();
        let render_offset = workspace.render_offset.pin().value();
        let mon_pos = monitor.position.get();
        let mon_size = monitor.size.get();
        if render_offset.x != 0.0 {
            let progress = render_offset.x / mon_size.x;

            if window_box.x < mon_pos.x {
                offset.x += (mon_pos.x - window_box.x) * progress;
            }
            if window_box.x + window_box.w > mon_pos.x + mon_size.x {
                offset.x += (window_box.x + window_box.w - mon_pos.x - mon_size.x) * progress;
            }
        } else if render_offset.y != 0.0 {
            let progress = render_offset.y / mon_size.y;

            if window_box.y < mon_pos.y {
                offset.y += (mon_pos.y - window_box.y) * progress;
            }
            if window_box.y + window_box.h > mon_pos.y + mon_size.y {
                offset.y += (window_box.y + window_box.h - mon_pos.y - mon_size.y) * progress;
            }
        }

        self.floating_offset
            .borrow_mut()
            .set(offset, FloatingOffsetSource::Workspace);
    }

    /// Handles the focus anim update.
    pub fn on_focus_anim_update(&self) {
        for decoration in self.window_decorations.snapshot() {
            if !self.contains_decoration(&decoration) {
                continue;
            }
            decoration.on_window_focus();
        }
    }

    /// The refresh values.
    pub fn refresh_values(&self) {
        thread_local! {
            static PINACTIVEALPHA: ConfigValue<f32> = ConfigValue::new("decoration:inactive_opacity");
            static PACTIVEALPHA: ConfigValue<f32> = ConfigValue::new("decoration:active_opacity");
            static PFULLSCREENALPHA: ConfigValue<f32> = ConfigValue::new("decoration:fullscreen_opacity");
            static PDIMSTRENGTH: ConfigValue<f32> = ConfigValue::new("decoration:dim_strength");
            static PDIMENABLED: ConfigValue<i64> = ConfigValue::new("decoration:dim_inactive");
            static PDIMMODAL: ConfigValue<i64> = ConfigValue::new("decoration:dim_modal");
        }

        let window = self.window.pin();
        let is_shadowed_by_modal = window.backend().traits().has_modal_child;
        let is_focused = window.self_.get() == focus_state().window();

        if fullscreen_controller()
            .get_fullscreen_modes(&window.self_.lock())
            .internal
            == FullscreenMode::Fullscreen
        {
            let value = window
                .rule_applicator
                .alpha_fullscreen()
                .borrow()
                .value_or_default()
                .apply_alpha(PFULLSCREENALPHA.with(|v| v.get()));
            self.alpha(WindowAlpha::Active).pin().assign(value);
        } else if is_focused {
            let value = window
                .rule_applicator
                .alpha()
                .borrow()
                .value_or_default()
                .apply_alpha(PACTIVEALPHA.with(|v| v.get()));
            self.alpha(WindowAlpha::Active).pin().assign(value);
        } else {
            let value = window
                .rule_applicator
                .alpha_inactive()
                .borrow()
                .value_or_default()
                .apply_alpha(PINACTIVEALPHA.with(|v| v.get()));
            self.alpha(WindowAlpha::Active).pin().assign(value);
        }

        let mut goal_dim: f32;
        if is_focused
            || window.rule_applicator.no_dim().borrow().value_or_default()
            || PDIMENABLED.with(|v| v.get()) == 0
        {
            goal_dim = 0.0;
        } else {
            goal_dim = PDIMSTRENGTH.with(|v| v.get());
        }

        if is_shadowed_by_modal && PDIMMODAL.with(|v| v.get()) != 0 {
            goal_dim += (1.0 - goal_dim) / 2.0;
        }

        self.set_dim_percent(goal_dim);

        for decoration in self.window_decorations.snapshot() {
            if !self.contains_decoration(&decoration) {
                continue;
            }
            decoration.update_state();
        }

        self.update_decorations();
    }

    /// The animate out.
    pub fn animate_out(&self) -> ViewAnimationContext {
        self.animation_controller.animate_out()
    }

    /// Applies the animate in.
    pub fn apply_animate_in(&self) {
        self.animation_controller
            .apply(&self.animation_controller.animate_in());
    }
}
