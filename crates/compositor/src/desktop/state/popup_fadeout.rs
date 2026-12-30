// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `PopupFadeout::new()` and the members' `Mut` setters replace a constructor with member assignments; the workspace snapshot argument of `create` is passed explicitly (null when there is none).
// The renderer's monitor damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests of other units: no damage).

use std::rc::Rc;

use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared};

use crate::animation::animation_manager::mgr as animation_mgr;
use crate::animation::controller::view_animation_controller::IViewAnimationController;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{LayerSurfaceWp, MonitorWp, WindowWp};
use crate::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutRenderEffects, FadeoutSource, FadeoutSourceInfo, IFadeout,
    i_fadeout_effects_base,
};
use crate::desktop::view::popup::Popup;
use crate::desktop::view::types::geometric_animated::GeometricAnimated;
use crate::desktop::view::window::window::WindowState;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;

thread_local! {
    static PBLURPOPUPS: ConfigValue<Integer> = ConfigValue::new("decoration:blur:popups");
    static PBLUR: ConfigValue<Integer> = ConfigValue::new("decoration:blur:enabled");
    static PBLURIGNOREA: ConfigValue<Float> = ConfigValue::new("decoration:blur:popups_ignorealpha");
}

/// Whether a popup is blurred.
fn should_blur_popup() -> bool {
    PBLURPOPUPS.with(|p| p.get()) != 0 && PBLUR.with(|p| p.get()) != 0
}

/// Damages the monitor of a fadeout.
fn damage_fadeout_monitor(monitor: &MonitorWp) {
    let monitor = monitor.lock();
    if monitor.valid() {
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_monitor(&monitor);
        }
    }
}

/// Damages the monitor of a weak fadeout.
fn damage_weak_fadeout(fadeout: &Wp<PopupFadeout>) {
    let fadeout = fadeout.lock();
    if fadeout.valid() {
        damage_fadeout_monitor(&fadeout.monitor());
    }
}

/// The popup fadeout.
pub struct PopupFadeout {
    /// The embedded `IFadeout` members.
    base: FadeoutBase,
    /// The embedded `GeometricAnimated` (the real position and size).
    pub geometric: GeometricAnimated,

    /// The monitor.
    monitor: Mut<MonitorWp>,
    /// The window owner.
    window_owner: Mut<WindowWp>,
    /// The layer owner.
    layer_owner: Mut<LayerSurfaceWp>,
    /// The z index.
    z_index: Mut<i32>,
    /// The alpha.
    alpha: Mut<AnimVarUp<f32>>,
}

impl Object for PopupFadeout {}
crate::impl_geometric_animated!(PopupFadeout, geometric);
hyperwm_utils::impl_castable!(
    PopupFadeout: dyn IFadeout,
    dyn crate::desktop::view::types::geometric::IGeometric
);

impl PopupFadeout {
    /// Creates the fadeout.
    fn new() -> PopupFadeout {
        PopupFadeout {
            base: FadeoutBase::default(),
            geometric: GeometricAnimated::new(),
            monitor: Mut::new(Wp::default()),
            window_owner: Mut::new(Wp::default()),
            layer_owner: Mut::new(Wp::default()),
            z_index: Mut::new(0),
            alpha: Mut::new(Up::null()),
        }
    }

    /// Creates the fadeout of a popup with its snapshot, source alpha and
    /// workspace snapshot.
    pub fn create(
        popup: &Sp<Popup>,
        snapshot: Sp<dyn IFramebuffer>,
        source_alpha: f32,
        workspace_snapshot: Sp<dyn IFramebuffer>,
    ) -> Sp<PopupFadeout> {
        if !popup.valid() || (!snapshot.valid() && !workspace_snapshot.valid()) {
            return Sp::null();
        }

        let monitor = popup.get_monitor();
        if !monitor.valid() {
            return Sp::null();
        }

        let fadeout = make_shared(PopupFadeout::new());
        fadeout.monitor.set(monitor.downgrade());
        fadeout.base.framebuffer.set(snapshot);
        fadeout.base.workspace_framebuffer.set(workspace_snapshot);

        let window = popup.window_owner();
        if window.valid() {
            fadeout.window_owner.set(window.downgrade());
            fadeout.base.source.set(FadeoutSourceInfo {
                type_: FadeoutSource::Window,
                workspace: window.workspace.get().downgrade(),
                pinned: window.is_floating() && (window.state.get() & WindowState::PINNED).any(),
                no_screen_share: window
                    .rule_applicator
                    .no_screen_share()
                    .borrow()
                    .value_or_default(),
            });
        } else {
            let layer = popup.layer_owner();
            if layer.valid() {
                fadeout.layer_owner.set(layer.downgrade());
                fadeout.base.source.set(FadeoutSourceInfo {
                    type_: FadeoutSource::Layer,
                    no_screen_share: layer
                        .rule_applicator
                        .pin()
                        .no_screen_share()
                        .borrow()
                        .value_or_default(),
                    ..FadeoutSourceInfo::default()
                });
            }
        }

        let pblurignorea = PBLURIGNOREA.with(|p| p.get());
        if should_blur_popup() {
            {
                let mut effects = fadeout.base.effects.borrow_mut(); // leaf
                effects.texture_blur.enabled = true;
                effects.texture_blur.block_blur_optimization = Some(true);
            }

            let player = popup.layer_owner();
            let ignore_alpha = if player.valid()
                && player
                    .rule_applicator
                    .pin()
                    .ignore_alpha()
                    .borrow()
                    .has_value()
            {
                player
                    .rule_applicator
                    .pin()
                    .ignore_alpha()
                    .borrow()
                    .value_or_default()
                    .max(0.01)
            } else {
                pblurignorea.max(0.01)
            };
            fadeout.base.effects.borrow_mut().texture_blur.ignore_alpha = Some(ignore_alpha);
        }

        let animctx = popup.animation_controller.animate_out();

        let mgr = animation_mgr().pin();
        mgr.create_animation(
            &animctx.pos.from,
            &fadeout.geometric.real_position,
            animation_tree()
                .pin()
                .get_animation_property_config("fadePopupsOut"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &animctx.size.from,
            &fadeout.geometric.real_size,
            animation_tree()
                .pin()
                .get_animation_property_config("fadePopupsOut"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &source_alpha,
            &fadeout.alpha,
            animation_tree()
                .pin()
                .get_animation_property_config("fadePopupsOut"),
            AVarDamagePolicy::None,
        );
        drop(mgr);
        let weak: Wp<PopupFadeout> = fadeout.downgrade();
        fadeout
            .alpha
            .pin()
            .set_update_callback(Rc::new(move |_| damage_weak_fadeout(&weak)));
        fadeout.alpha.pin().set_value_and_warp(source_alpha);
        fadeout.alpha.pin().assign(animctx.alpha.to);

        fadeout
    }
}

impl IFadeout for PopupFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }

    /// The monitor.
    fn monitor(&self) -> MonitorWp {
        self.monitor.get()
    }

    /// The plane.
    fn plane(&self) -> FadeoutPlane {
        FadeoutPlane::Popup
    }

    /// The z index of the fadeout.
    fn z_index(&self) -> i32 {
        self.z_index.get()
    }

    /// The render box of the fadeout.
    fn render_box(&self) -> CBox {
        let monitor = self.monitor.get().lock();
        if monitor.valid() {
            CBox::from_pos_size(Default::default(), monitor.transformed_size.get())
        } else {
            CBox::default()
        }
    }

    /// The alpha.
    fn alpha(&self) -> f32 {
        self.alpha.pin().value()
    }

    /// The done.
    fn done(&self) -> bool {
        self.alpha.pin().value() == 0.0 && !self.alpha.pin().is_being_animated()
    }

    /// The effects.
    fn effects(&self) -> FadeoutRenderEffects {
        let mut effects = i_fadeout_effects_base(self);

        if effects.texture_blur.enabled {
            effects.texture_blur.alpha = self.alpha().max(0.0).sqrt();
        }

        effects
    }

    /// The source.
    fn source(&self) -> FadeoutSourceInfo {
        let mut source = self.base.source.get();
        let window = self.window_owner.get().lock();
        if window.valid() {
            source.no_screen_share |= window
                .rule_applicator
                .no_screen_share()
                .borrow()
                .value_or_default();
        }
        let layer = self.layer_owner.get().lock();
        if layer.valid() {
            source.no_screen_share |= layer
                .rule_applicator
                .pin()
                .no_screen_share()
                .borrow()
                .value_or_default();
        }
        source
    }
}
