// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `WindowFadeout::new()` and the members' `Mut` setters replace a constructor with member assignments; the workspace snapshot argument of `create` is passed explicitly (null when there is none).
// The renderer's monitor damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests of other units: no damage).
// HyperWM adds the embedded shell's unmap effect (hyperwm-embed's `effects` module; unit embed-render,
// docs/PICTURE.md): a fadeout remembers the address of its window (the shell's window id), the shell's effect holds it
// (`hold`: its geometry and opacity stop where they are and `done()` stays false until `release`), and while held it is
// drawn through the shell's `WindowTransform` (`set_shell_transform`: moved, scaled around the window's centre, with
// the transform's opacity and clip). `crate::embed::transforms` offers the effect, holds the fadeout it finds for the
// window and releases it when the shell finishes the effect or goes.

use std::rc::Rc;

use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_embed::effects::WindowTransform;
use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared};

use crate::animation::animation_manager::mgr as animation_mgr;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{MonitorWp, WindowSp};
use crate::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutPreBlur, FadeoutRenderEffects, FadeoutSource,
    FadeoutSourceInfo, IFadeout, i_fadeout_effects_base,
};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_animated::GeometricAnimated;
use crate::desktop::view::window::window::WindowState;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;

/// The z index of a window.
fn window_z_index(window: &WindowSp) -> i32 {
    let windows = window_state().windows();
    match windows.iter().position(|w| w == window) {
        Some(i) => i as i32,
        None => 0,
    }
}

thread_local! {
    static PBLUR: ConfigValue<Integer> = ConfigValue::new("decoration:blur:enabled");
    static PBLURXRAY: ConfigValue<Integer> = ConfigValue::new("decoration:blur:xray");
    static PDIMAROUND: ConfigValue<Float> = ConfigValue::new("decoration:dim_around");
}

/// Whether a window is blurred.
fn should_blur_window(window: &WindowSp) -> bool {
    if PBLUR.with(|p| p.get()) == 0 {
        return false;
    }

    if window.rule_applicator.no_blur().borrow().value_or_default()
        || window.rule_applicator.rgbx().borrow().value_or_default()
        || window.presentation().opaque()
    {
        return false;
    }

    let surface = window.wl_surface();
    if surface.valid() && surface.has_background_effect.get() {
        return !surface.blur_region.borrow().empty();
    }

    true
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
fn damage_weak_fadeout(fadeout: &Wp<WindowFadeout>) {
    let fadeout = fadeout.lock();
    if fadeout.valid() {
        damage_fadeout_monitor(&fadeout.monitor());
    }
}

/// The window fadeout.
pub struct WindowFadeout {
    /// The embedded `IFadeout` members.
    base: FadeoutBase,
    /// The embedded `GeometricAnimated` (the real position and size).
    pub geometric: GeometricAnimated,

    /// The monitor.
    monitor: Mut<MonitorWp>,
    /// The plane.
    plane: Mut<FadeoutPlane>,
    /// The z index.
    z_index: Mut<i32>,
    /// The source pos.
    source_pos: Mut<Vector2D>,
    /// The source size.
    source_size: Mut<Vector2D>,
    /// The alpha.
    alpha: Mut<AnimVarUp<f32>>,

    /// The blur.
    blur: Mut<bool>,
    /// The blur xray.
    blur_xray: Mut<bool>,
    /// The rounding.
    rounding: Mut<i32>,
    /// The rounding power.
    rounding_power: Mut<f32>,

    /// HyperWM: the address of the window it shows (the embedded shell's
    /// window id).
    window_addr: Mut<u64>,
    /// HyperWM: held by the shell's unmap effect.
    held: Mut<bool>,
    /// HyperWM: the shell's transform while it is held.
    shell_transform: Mut<Option<WindowTransform>>,
}

impl Object for WindowFadeout {}
crate::impl_geometric_animated!(WindowFadeout, geometric);
hyperwm_utils::impl_castable!(
    WindowFadeout: dyn IFadeout,
    dyn crate::desktop::view::types::geometric::IGeometric
);

impl WindowFadeout {
    /// Creates the fadeout.
    fn new() -> WindowFadeout {
        WindowFadeout {
            base: FadeoutBase::default(),
            geometric: GeometricAnimated::new(),
            monitor: Mut::new(Wp::default()),
            plane: Mut::new(FadeoutPlane::WindowTiled),
            z_index: Mut::new(0),
            source_pos: Mut::new(Vector2D::default()),
            source_size: Mut::new(Vector2D::default()),
            alpha: Mut::new(Up::null()),
            blur: Mut::new(false),
            blur_xray: Mut::new(false),
            rounding: Mut::new(0),
            rounding_power: Mut::new(2.0),
            window_addr: Mut::new(0),
            held: Mut::new(false),
            shell_transform: Mut::new(None),
        }
    }

    /// Creates the fadeout of a window with its snapshot, source alpha and
    /// workspace snapshot.
    pub fn create(
        window: &WindowSp,
        snapshot: Sp<dyn IFramebuffer>,
        source_alpha: f32,
        workspace_snapshot: Sp<dyn IFramebuffer>,
    ) -> Sp<WindowFadeout> {
        if !window.valid() || (!snapshot.valid() && !workspace_snapshot.valid()) {
            return Sp::null();
        }

        let monitor = window.monitor.get().lock();
        if !monitor.valid() {
            return Sp::null();
        }

        let fadeout = make_shared(WindowFadeout::new());
        fadeout.monitor.set(monitor.downgrade());
        fadeout.window_addr.set(window.addr() as u64);
        fadeout
            .base
            .workspace
            .set(window.workspace.get().downgrade());
        fadeout.base.framebuffer.set(snapshot);
        fadeout.base.workspace_framebuffer.set(workspace_snapshot);
        fadeout.z_index.set(window_z_index(window));
        fadeout
            .source_pos
            .set(window.position(GeometricValueType::Current) - monitor.position.get());
        fadeout
            .source_size
            .set(window.size(GeometricValueType::Current));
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
        let overfullscreen = window.is_floating()
            && window.should_render_over_fullscreen()
            && window.workspace.valid()
            && fullscreen_controller().has_fullscreen_workspace(&window.workspace.get(), true);
        fadeout.plane.set(if !window.is_floating() {
            FadeoutPlane::WindowTiled
        } else if overfullscreen {
            FadeoutPlane::WindowOverFullscreen
        } else {
            FadeoutPlane::WindowFloating
        });
        fadeout
            .rounding
            .set(window.presentation().rounding() as i32);
        fadeout
            .rounding_power
            .set(window.presentation().rounding_power());
        fadeout.blur.set(should_blur_window(window));
        fadeout.blur_xray.set(
            window
                .rule_applicator
                .xray()
                .borrow()
                .value_or(PBLURXRAY.with(|p| p.get()) != 0),
        );

        let pdimaround = PDIMAROUND.with(|p| p.get());
        if pdimaround != 0.0
            && window
                .rule_applicator
                .dim_around()
                .borrow()
                .value_or_default()
        {
            fadeout.base.effects.borrow_mut().dim_around_alpha = pdimaround;
        }

        let animctx = window.presentation().animate_out();

        let mgr = animation_mgr().pin();
        mgr.create_animation(
            &animctx.pos.from,
            &fadeout.geometric.real_position,
            animation_tree()
                .pin()
                .get_animation_property_config("windowsOut"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &animctx.size.from,
            &fadeout.geometric.real_size,
            animation_tree()
                .pin()
                .get_animation_property_config("windowsOut"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &source_alpha,
            &fadeout.alpha,
            animation_tree()
                .pin()
                .get_animation_property_config("fadeOut"),
            AVarDamagePolicy::None,
        );
        drop(mgr);

        let weak: Wp<WindowFadeout> = fadeout.downgrade();
        let damage: Rc<dyn Fn(Wp<dyn IBaseAnimatedVariable>)> =
            Rc::new(move |_| damage_weak_fadeout(&weak));
        fadeout
            .geometric
            .real_position
            .pin()
            .set_update_callback(damage.clone());
        fadeout
            .geometric
            .real_size
            .pin()
            .set_update_callback(damage.clone());
        fadeout.alpha.pin().set_update_callback(damage);

        fadeout
            .geometric
            .real_position
            .pin()
            .set_value_and_warp(animctx.pos.from);
        fadeout
            .geometric
            .real_size
            .pin()
            .set_value_and_warp(animctx.size.from);
        fadeout.alpha.pin().set_value_and_warp(source_alpha);

        fadeout.geometric.real_position.pin().assign(animctx.pos.to);
        fadeout.geometric.real_size.pin().assign(animctx.size.to);
        fadeout.alpha.pin().assign(animctx.alpha.to);

        if window.backend().traits().suggests_no_border {
            fadeout.geometric.real_position.pin().warp(true, true);
            fadeout.geometric.real_size.pin().warp(true, true);
        }

        // HyperWM: a shell that took this window's unmap effect holds the
        // fadeout from its first frame on.
        crate::embed::transforms::window_fadeout_created(window, &fadeout);

        fadeout
    }

    /// HyperWM: the address of the window the fadeout shows (the embedded
    /// shell's window id).
    pub fn window_addr(&self) -> u64 {
        self.window_addr.get()
    }

    /// HyperWM: holds the fadeout for the shell's unmap effect: its position,
    /// size and opacity stay where they are now, and it is not done until
    /// [`WindowFadeout::release`].
    pub fn hold(&self) {
        self.held.set(true);
        let position = self.geometric.real_position.pin().value();
        self.geometric
            .real_position
            .pin()
            .set_value_and_warp(position);
        let size = self.geometric.real_size.pin().value();
        self.geometric.real_size.pin().set_value_and_warp(size);
        let alpha = self.alpha.pin().value();
        self.alpha.pin().set_value_and_warp(alpha);
        damage_fadeout_monitor(&self.monitor.get());
    }

    /// HyperWM: the shell finished its unmap effect (or went): the fadeout
    /// is done at once (the shell animated the window out) and goes with the
    /// next cleanup.
    pub fn release(&self) {
        if !self.held.get() {
            return;
        }
        self.held.set(false);
        self.shell_transform.set(None);
        self.alpha.pin().set_value_and_warp(0.0);
        let position = self.geometric.real_position.pin().value();
        self.geometric
            .real_position
            .pin()
            .set_value_and_warp(position);
        let size = self.geometric.real_size.pin().value();
        self.geometric.real_size.pin().set_value_and_warp(size);
        damage_fadeout_monitor(&self.monitor.get());
    }

    /// HyperWM: whether the shell's unmap effect holds the fadeout.
    pub fn held(&self) -> bool {
        self.held.get()
    }

    /// HyperWM: the shell's transform of the held fadeout (`None`: drawn
    /// where it is).
    pub fn set_shell_transform(&self, transform: Option<WindowTransform>) {
        self.shell_transform.set(transform);
        damage_fadeout_monitor(&self.monitor.get());
    }

    /// HyperWM: the shell's transform of the fadeout.
    pub fn shell_transform(&self) -> Option<WindowTransform> {
        self.shell_transform.get()
    }

    /// HyperWM: the window's global logical box as drawn: its animated box,
    /// through the shell's transform (moved, scaled around its centre).
    pub fn drawn_box(&self) -> CBox {
        let position = self.geometric.real_position.pin().value();
        let size = self.geometric.real_size.pin().value();
        let b = CBox::from_pos_size(position, size);
        let Some(t) = self.shell_transform.get() else {
            return b;
        };
        let center = b.middle();
        let (sx, sy) = t.scale;
        CBox::new(
            center.x + (b.x - center.x) * sx + t.translate.x,
            center.y + (b.y - center.y) * sy + t.translate.y,
            b.w * sx,
            b.h * sy,
        )
    }

    /// HyperWM: the shell's clip in the monitor's pixels, `None` without one.
    fn clip_pixels(&self) -> Option<CBox> {
        let clip = self.shell_transform.get()?.clip?;
        let monitor = self.monitor.get().lock();
        if !monitor.valid() {
            return Some(CBox::default());
        }
        let mut b = CBox::new(clip.x, clip.y, clip.width, clip.height);
        b.translate(&(-monitor.position.get()))
            .scale(monitor.scale.get() as f64);
        Some(b)
    }
}

/// HyperWM: the newest fadeout of the window at `window_addr` (the embedded
/// shell's window id), null when it has none.
pub fn find_window_fadeout(window_addr: u64) -> Sp<WindowFadeout> {
    crate::desktop::state::fading_out_state::fading_out_state()
        .fadeouts()
        .iter()
        .rev()
        .map(dynamic_pointer_cast::<WindowFadeout, _>)
        .find(|f| f.valid() && f.window_addr() == window_addr)
        .unwrap_or_default()
}

impl IFadeout for WindowFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }

    /// The monitor.
    fn monitor(&self) -> MonitorWp {
        self.monitor.get()
    }

    /// The plane.
    fn plane(&self) -> FadeoutPlane {
        self.plane.get()
    }

    /// The z index of the fadeout.
    fn z_index(&self) -> i32 {
        self.z_index.get()
    }

    /// The render box of the fadeout.
    fn render_box(&self) -> CBox {
        let monitor = self.monitor.get().lock();
        let source_size = self.source_size.get();
        if !monitor.valid() || source_size.x == 0.0 || source_size.y == 0.0 {
            return CBox::default();
        }

        // HyperWM: through the shell's transform while it holds the fadeout.
        let drawn = self.drawn_box();
        let real_size = drawn.size();
        let real_position = drawn.pos();
        let source_pos = self.source_pos.get();
        let scale = Vector2D::new(real_size.x / source_size.x, real_size.y / source_size.y);
        let mon_pos = monitor.position.get();
        let mon_scale = monitor.scale.get() as f64;
        let transformed = monitor.transformed_size.get();

        CBox::new(
            ((real_position.x - mon_pos.x) * mon_scale) - ((source_pos.x * mon_scale) * scale.x),
            ((real_position.y - mon_pos.y) * mon_scale) - ((source_pos.y * mon_scale) * scale.y),
            transformed.x * scale.x,
            transformed.y * scale.y,
        )
    }

    /// The alpha.
    fn alpha(&self) -> f32 {
        let alpha = self.alpha.pin().value();
        // HyperWM: the shell's transform's opacity; nothing shows through an
        // empty clip.
        match self.shell_transform.get() {
            Some(t) => {
                if self.clip_pixels().is_some_and(|c| c.w <= 0.0 || c.h <= 0.0) {
                    return 0.0;
                }
                alpha * t.opacity.clamp(0.0, 1.0)
            }
            None => alpha,
        }
    }

    /// HyperWM: the shell's clip while it holds the fadeout.
    fn clip_box(&self) -> CBox {
        self.clip_pixels().unwrap_or_default()
    }

    /// The done.
    fn done(&self) -> bool {
        // HyperWM: never while the shell's unmap effect holds it.
        !self.held.get()
            && self.alpha.pin().value() == 0.0
            && !self.alpha.pin().is_being_animated()
            && !self.geometric.real_position.pin().is_being_animated()
            && !self.geometric.real_size.pin().is_being_animated()
    }

    /// The effects.
    fn effects(&self) -> FadeoutRenderEffects {
        let mut effects = i_fadeout_effects_base(self);
        effects.dim_around_alpha *= self.alpha();

        let monitor = self.monitor.get().lock();
        if self.blur.get() && monitor.valid() {
            // HyperWM: the box as drawn (the shell's transform), in its clip.
            let mut box_ = self.drawn_box();
            box_.translate(&(-monitor.position.get()))
                .scale(monitor.scale.get() as f64)
                .round();
            if let Some(clip) = self.clip_pixels() {
                box_ = box_.intersection(&clip);
            }
            effects.pre_blur = Some(FadeoutPreBlur {
                box_,
                round: self.rounding.get(),
                rounding_power: self.rounding_power.get(),
                xray: self.blur_xray.get(),
                alpha: self.alpha().max(0.0).sqrt(),
            });
        }

        effects
    }
}
