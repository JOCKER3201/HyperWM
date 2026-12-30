// HyperWM: the shell's window transforms and window
// effects (hyperwm-embed's `effects` module).
//
// Owner (fleet Picture and tools): unit embed-render; docs/PICTURE.md section
// "The embedded shell's drawing".
//
// - A window transform (`Host::set_window_transform`) is a window
//   transformer in the window's list (`render::transformer`, the list the
//   window effects controller holds): the renderer draws the window into a
//   work buffer, the transformer draws that into its output buffer moved,
//   scaled around the window's centre, with its opacity and clip, and the
//   renderer draws the result back (as for wobble).
// - Window effects are offered when a window maps or unmaps, is minimized or
//   restored, enters or leaves fullscreen or maximized, and when an output's
//   workspace switches (`Shell::window_effect`, for a shell with
//   `ShellFeatures::window_effects`). With `EffectDecision::Take` the
//   animation of that change ends at once (its animated variables warp to
//   their goals) and the shell animates the windows with transforms until
//   `Host::finish_effect`.
// - The unmap effect is offered from the window's close event (after
//   `Event::WindowClosed`, while the window still exists). An unmapped window
//   is drawn from its fade-out snapshot (`desktop::state::window_fadeout`):
//   when the shell takes the effect, the fadeout made right after the event
//   is held (`WindowFadeout::hold`: the compositor's fade-out does not run, the
//   snapshot stays where the window was, at its opacity, and is not done),
//   the shell's transforms of that window id go to the fadeout (drawn moved,
//   scaled, with the transform's opacity and clip; the id stays valid after
//   the window is destroyed), and `Host::finish_effect` releases it (the
//   snapshot disappears at once). Without a snapshot (the `noanim` rule, or no
//   renderer) the effect still runs and finishes, with nothing to draw.
//
// Everything goes with the shell object: its transforms are removed and the
// effects it took finish (`drop_shell_transforms`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::mem::ManuallyDrop;

use hyperwm_embed::effects::{EffectDecision, WindowEffect, WindowEffectKind, WindowTransform};
use hyperwm_embed::geometry::Rect;
use hyperwm_embed::{EffectId, HostError, WindowId};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{WindowSp, WindowWp, WorkspaceSp, WorkspaceWp};
use crate::desktop::state::window_fadeout::{WindowFadeout, find_window_fadeout};
use crate::desktop::view::window::window::{WindowAlpha, WindowState};
use crate::embed::isolation;
use crate::embed::model::{self, find_window, rect, window_id, workspace_id};
use crate::embed::registration::G_EMBED_MANAGER;
use crate::event::event_bus::bus;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::render::context::RenderContext;
use crate::render::pass::clear_pass_element::ClearData;
use crate::render::renderer::G_RENDERER;
use crate::render::transformer::transformer::{
    IWindowTransformer, WindowTransformBuffer, WindowTransformContext, pixel_box_for_logical,
};
use crate::render::types::RenderProjectionType;
use crate::render::vulkan::{G_VULKAN, TextureRenderData};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
use crate::workspace::abstract_workspace::WorkspaceType;

// --------------------------------------------------------------------- //
// The transform as geometry

/// `transform` applied to a box of a window whose global logical box (with
/// its workspace and floating offsets) is `global`; `box_` is that window's
/// box in some space (global, or monitor-local), so the clip (global) is
/// moved into the same space.
pub fn transform_box(transform: &WindowTransform, box_: &CBox, global: &CBox) -> CBox {
    let center = box_.middle();
    let (sx, sy) = transform.scale;
    let mut out = CBox::new(
        center.x + (box_.x - center.x) * sx + transform.translate.x,
        center.y + (box_.y - center.y) * sy + transform.translate.y,
        box_.w * sx,
        box_.h * sy,
    );
    if let Some(clip) = &transform.clip {
        let delta = box_.pos() - global.pos();
        let clip = CBox::new(clip.x + delta.x, clip.y + delta.y, clip.width, clip.height);
        out = out.intersection(&clip);
    }
    out
}

/// The part of `input` (a box of the window before the transform, centred
/// on `current`'s centre) that `output` shows after it.
pub fn source_box(
    transform: &WindowTransform,
    current: &CBox,
    output: &CBox,
    input: &CBox,
) -> CBox {
    let center = current.middle();
    let (sx, sy) = transform.scale;
    if sx <= 0.0 || sy <= 0.0 {
        return CBox::default();
    }
    let x0 = center.x + (output.x - transform.translate.x - center.x) / sx;
    let y0 = center.y + (output.y - transform.translate.y - center.y) / sy;
    CBox::new(x0, y0, output.w / sx, output.h / sy).intersection(input)
}

/// The window's global logical box as the renderer damages it: its full
/// bounding box with its workspace's animated offset (unless pinned) and its
/// floating offset.
fn global_box(window: &WindowSp) -> CBox {
    let mut b = window.get_full_window_bounding_box();
    let workspace = window.workspace.get();
    if workspace.valid()
        && workspace.render_offset.pin().is_being_animated()
        && (window.state.get().0 & WindowState::PINNED.0) == 0
    {
        b.translate(&workspace.render_offset.pin().value());
    }
    b.translate(&window.presentation().floating_offset());
    b
}

// --------------------------------------------------------------------- //
// The transformer

/// The shell's transform of one window, as a window transformer.
pub struct ShellWindowTransformer {
    window: WindowWp,
    transform: Mut<WindowTransform>,
    active: Mut<bool>,
}

impl Object for ShellWindowTransformer {}
hyperwm_utils::impl_castable!(ShellWindowTransformer: dyn IWindowTransformer);

impl ShellWindowTransformer {
    /// The transformer of `window` with `transform`.
    pub fn new(window: WindowWp, transform: WindowTransform) -> ShellWindowTransformer {
        ShellWindowTransformer {
            window,
            transform: Mut::new(transform),
            active: Mut::new(true),
        }
    }

    /// The shell's transform.
    pub fn shell_transform(&self) -> WindowTransform {
        self.transform.get()
    }

    fn global(&self, fallback: &CBox) -> CBox {
        let window = self.window.lock();
        if window.valid() {
            global_box(&window)
        } else {
            *fallback
        }
    }
}

impl IWindowTransformer for ShellWindowTransformer {
    /// Draws the input buffer into a work buffer sized for the output box:
    /// moved, scaled around the window's centre, with the opacity and the
    /// clip.
    fn transform(
        &self,
        ctx: &RenderContext,
        input: &WindowTransformBuffer,
        context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        let pmonitor = context.monitor.lock();
        if !self.active.get()
            || context.standalone
            || context.rendering_snapshot
            || !pmonitor.valid()
            || !input.framebuffer.valid()
            || !input.framebuffer.get_texture().valid()
        {
            return input.clone();
        }
        let Some(renderer) = G_RENDERER.try_pin() else {
            return input.clone();
        };
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return input.clone();
        };

        let t = self.transform.get();
        let scale = f64::from(pmonitor.scale.get());
        let canvas_padding = 1.0 / scale;
        let mut padded_output = context.output_box;
        padded_output.expand(canvas_padding);
        let output_canvas = pixel_box_for_logical(&padded_output, scale);
        if output_canvas.empty() {
            return input.clone();
        }

        let out = renderer.get_work_buffer(ctx, Some(output_canvas.size()));
        if !out.valid() {
            return WindowTransformBuffer {
                framebuffer: input.framebuffer.clone(),
                box_: input.box_,
                success: false,
            };
        }

        // The input box (monitor pixels) through the transform, around the
        // centre of the window's box in pixels, without the clip (drawn as a
        // scissor below).
        let mut center = context.current_box.middle();
        center = Vector2D::new(center.x * scale, center.y * scale);
        let (sx, sy) = t.scale;
        let dest = CBox::new(
            center.x + (input.box_.x - center.x) * sx + t.translate.x * scale,
            center.y + (input.box_.y - center.y) * sy + t.translate.y * scale,
            input.box_.w * sx,
            input.box_.h * sy,
        );
        let mut local_dest = dest;
        local_dest.translate(&-output_canvas.pos());
        let clip = t.clip.map(|c| {
            let global = self.global(&context.current_box);
            let delta = context.current_box.pos() - global.pos();
            let mut clip = CBox::new(c.x + delta.x, c.y + delta.y, c.width, c.height);
            clip.scale(scale);
            clip.translate(&-output_canvas.pos());
            clip
        });

        let _bindings = vkimpl.binding_guard();
        let _state = ctx.save_draw_state();
        renderer.bind_fb(ctx, out.clone());
        let damage = Region::from_rect(0.0, 0.0, output_canvas.w.trunc(), output_canvas.h.trunc());
        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.damage = damage.clone();
            data.fb_size = output_canvas.size();
        }
        renderer.set_projection_type(ctx, RenderProjectionType::Export);
        renderer.draw_clear(
            ctx,
            &ClearData {
                color: crate::helpers::color::ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );
        let saved_clip = ctx.data.borrow().clip_box;
        if let Some(clip) = clip {
            if clip.empty() {
                return WindowTransformBuffer {
                    framebuffer: out,
                    box_: output_canvas,
                    success: true,
                };
            }
            ctx.data.borrow_mut().clip_box = clip;
        }
        vkimpl.render_texture(
            ctx,
            input.framebuffer.get_texture(),
            &local_dest,
            TextureRenderData {
                damage: Some(damage),
                a: t.opacity.clamp(0.0, 1.0),
                ..Default::default()
            },
        );
        ctx.data.borrow_mut().clip_box = saved_clip;

        WindowTransformBuffer {
            framebuffer: out,
            box_: output_canvas,
            success: true,
        }
    }

    /// Between wobble (10) and motion blur (100).
    fn priority(&self) -> i32 {
        50
    }

    fn active(&self) -> bool {
        self.active.get()
    }

    fn transformed_extents(&self, current_box: &CBox) -> CBox {
        if !self.active.get() {
            return *current_box;
        }
        transform_box(
            &self.transform.get(),
            current_box,
            &self.global(current_box),
        )
    }

    fn source_box_for_output(&self, output_box: &CBox, input_box: &CBox) -> CBox {
        if !self.active.get() {
            return output_box.intersection(input_box);
        }
        source_box(&self.transform.get(), input_box, output_box, input_box)
    }

    /// Where the window was and where it is now.
    fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        let moved = self.transformed_extents(current_box);
        if moved.empty() {
            return *current_box;
        }
        let x0 = moved.x.min(current_box.x);
        let y0 = moved.y.min(current_box.y);
        let x1 = (moved.x + moved.w).max(current_box.x + current_box.w);
        let y1 = (moved.y + moved.h).max(current_box.y + current_box.h);
        CBox::new(x0, y0, x1 - x0, y1 - y0)
    }
}

// --------------------------------------------------------------------- //
// State

/// An effect the shell took.
struct TakenEffect {
    kind: WindowEffectKind,
    windows: Vec<WindowId>,
}

/// A window's unmap effect the shell took: the fadeout it holds.
struct UnmapHold {
    effect: u64,
    /// The window that unmapped (its id may be reused once it is gone).
    window: WindowWp,
    /// Its fadeout, once made (null without a snapshot).
    fadeout: Wp<WindowFadeout>,
    /// The shell's transform of it (also one set before the fadeout exists).
    transform: Option<WindowTransform>,
}

#[derive(Default)]
struct Transforms {
    /// Windows with a transform of the shell.
    transformed: BTreeMap<WindowId, WindowWp>,
    next_effect: u64,
    effects: BTreeMap<u64, TakenEffect>,
    /// The windows whose unmap effect the shell took and has not finished.
    unmaps: BTreeMap<WindowId, UnmapHold>,
    /// The fullscreen and maximized state each window was last seen in.
    fullscreen: BTreeMap<WindowId, (bool, bool)>,
    /// The workspace each output showed last (by monitor id).
    active_workspaces: BTreeMap<i64, WorkspaceWp>,
    listeners: Vec<ListenerHandle>,
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md
    // section 5); everything goes in `drop_shell_transforms` and `remove_effect_offering`.
    static TRANSFORMS: ManuallyDrop<RefCell<Transforms>> = ManuallyDrop::new(RefCell::new(Transforms::default()));
}

fn with_transforms<R>(f: impl FnOnce(&mut Transforms) -> R) -> R {
    TRANSFORMS.with(|t| f(&mut t.borrow_mut()))
}

/// Damages the window where it is drawn now (its transform included).
fn damage_window(window: &WindowSp) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_window(window, true);
    }
}

/// Sets the window transform.
pub fn set_window_transform(
    id: WindowId,
    transform: Option<WindowTransform>,
) -> Result<(), HostError> {
    if G_EMBED_MANAGER.try_pin().is_none() {
        return Err(HostError::Failed("no shell is embedded".into()));
    }
    let window = find_window(id);
    if !window.valid() && !with_transforms(|s| s.unmaps.contains_key(&id)) {
        return Err(HostError::NoSuchWindow(id));
    }
    if let Some(t) = &transform {
        let finite = t.translate.x.is_finite()
            && t.translate.y.is_finite()
            && t.scale.0.is_finite()
            && t.scale.1.is_finite()
            && t.opacity.is_finite()
            && t.clip.is_none_or(|c| {
                c.x.is_finite() && c.y.is_finite() && c.width.is_finite() && c.height.is_finite()
            });
        if !finite || t.scale.0 <= 0.0 || t.scale.1 <= 0.0 {
            return Err(HostError::InvalidArgument(format!(
                "a window transform needs finite values and a scale above zero ({t:?})"
            )));
        }
    }
    let transform = transform.map(|mut t| {
        t.opacity = t.opacity.clamp(0.0, 1.0);
        t
    });
    // A window whose unmap effect the shell runs: its fadeout.
    if set_unmap_transform(id, &window, transform) {
        return Ok(());
    }
    // Where it was drawn before.
    damage_window(&window);
    let list = window.effects().transformers();
    let existing = list.get::<ShellWindowTransformer>();
    match transform {
        Some(t) => {
            if existing.valid() {
                existing.transform.set(t);
                existing.active.set(true);
            } else {
                list.emplace(ShellWindowTransformer::new(window.downgrade(), t));
            }
            with_transforms(|s| s.transformed.insert(id, window.downgrade()));
        }
        None => {
            if existing.valid() {
                existing.active.set(false);
                list.remove_inactive();
            }
            with_transforms(|s| s.transformed.remove(&id));
        }
    }
    // Where it is drawn now.
    damage_window(&window);
    Ok(())
}

/// The unmap hold the shell's transforms of `id` go to: there is one, and
/// `window` (the window with that id now) is the window that unmapped, or no
/// window has the id any more.
fn unmap_hold_applies(s: &Transforms, id: WindowId, window: &WindowSp) -> bool {
    s.unmaps
        .get(&id)
        .is_some_and(|hold| !window.valid() || hold.window.lock() == *window)
}

/// The shell's transform of a window whose unmap effect it runs: kept with
/// the hold and drawn by its fadeout. False when the window has no such
/// effect.
fn set_unmap_transform(
    id: WindowId,
    window: &WindowSp,
    transform: Option<WindowTransform>,
) -> bool {
    let fadeout = with_transforms(|s| {
        if !unmap_hold_applies(s, id, window) {
            return None;
        }
        let hold = s.unmaps.get_mut(&id)?;
        hold.transform = transform;
        Some(hold.fadeout.clone())
    });
    let Some(fadeout) = fadeout else {
        return false;
    };
    if let Some(fadeout) = fadeout.try_pin() {
        fadeout.set_shell_transform(transform);
    }
    true
}

/// The shell's transform of a window, if it set one (tests); for a window
/// whose unmap effect it runs, the transform of its fadeout.
pub fn window_transform(id: WindowId) -> Option<WindowTransform> {
    let window = find_window(id);
    if let Some(t) =
        with_transforms(|s| unmap_hold_applies(s, id, &window).then(|| s.unmaps[&id].transform))
    {
        return t;
    }
    if !window.valid() {
        return None;
    }
    let t = window
        .effects()
        .transformers()
        .get::<ShellWindowTransformer>();
    (t.valid() && t.active.get()).then(|| t.transform.get())
}

/// The fadeout an unmap effect of the shell holds for `id`, null when there
/// is none (tests).
pub fn held_fadeout(id: WindowId) -> Sp<WindowFadeout> {
    with_transforms(|s| s.unmaps.get(&id).map(|hold| hold.fadeout.lock())).unwrap_or_default()
}

/// Releases unmap holds (their fadeouts are done at once).
fn release_unmaps(holds: Vec<(WindowId, UnmapHold)>) {
    for (id, hold) in holds {
        let mut fadeout = hold.fadeout.lock();
        if !fadeout.valid() {
            // Made without the hold being recorded (it never is otherwise):
            // the window's newest fadeout, when held.
            fadeout = find_window_fadeout(id.0);
        }
        if fadeout.valid() && fadeout.held() {
            fadeout.release();
        }
    }
}

/// The fadeout of a window that unmapped was made (`WindowFadeout::create`,
/// right after the close event): a shell that took the window's unmap
/// effect holds it, with the transform it set so far.
pub(crate) fn window_fadeout_created(window: &WindowSp, fadeout: &Sp<WindowFadeout>) {
    let id = window_id(window);
    let transform = with_transforms(|s| {
        let hold = s.unmaps.get_mut(&id)?;
        if hold.window.lock() != *window || hold.fadeout.valid() {
            return None;
        }
        hold.fadeout = fadeout.downgrade();
        Some(hold.transform)
    });
    if let Some(transform) = transform {
        fadeout.hold();
        fadeout.set_shell_transform(transform);
    }
}

/// Finishes the effect.
pub fn finish_effect(effect: EffectId) -> Result<(), HostError> {
    match with_transforms(|s| s.effects.remove(&effect.0)) {
        Some(taken) => {
            if taken.kind == WindowEffectKind::Unmap {
                let holds = with_transforms(|s| {
                    let ids: Vec<WindowId> = s
                        .unmaps
                        .iter()
                        .filter(|(_, hold)| hold.effect == effect.0)
                        .map(|(id, _)| *id)
                        .collect();
                    ids.into_iter()
                        .filter_map(|id| s.unmaps.remove(&id).map(|hold| (id, hold)))
                        .collect()
                });
                release_unmaps(holds);
            }
            crate::log!(
                Debug,
                "embed: the shell finished its effect {} ({:?} on {} windows)",
                effect.0,
                taken.kind,
                taken.windows.len()
            );
            Ok(())
        }
        None => Err(HostError::InvalidArgument(format!(
            "no running effect {}",
            effect.0
        ))),
    }
}

/// The effects the shell took and has not finished (tests).
pub fn running_effects() -> Vec<EffectId> {
    with_transforms(|s| s.effects.keys().map(|id| EffectId(*id)).collect())
}

/// The shell object goes: its transforms are removed (the windows are drawn
/// where they are) and the effects it took finish.
pub(crate) fn drop_shell_transforms() {
    let (windows, effects, unmaps) = with_transforms(|s| {
        (
            std::mem::take(&mut s.transformed),
            std::mem::take(&mut s.effects),
            std::mem::take(&mut s.unmaps),
        )
    });
    drop(effects);
    // The fadeouts its unmap effects held are done.
    release_unmaps(unmaps.into_iter().collect());
    for (_, window) in windows {
        let window = window.lock();
        if !window.valid() {
            continue;
        }
        damage_window(&window);
        let list = window.effects().transformers();
        let t = list.get::<ShellWindowTransformer>();
        if t.valid() {
            t.active.set(false);
            list.remove_inactive();
        }
    }
}

// --------------------------------------------------------------------- //
// Window effects

/// Whether the registered shell answers window effects.
fn shell_takes_effects() -> bool {
    G_EMBED_MANAGER.try_pin().is_some_and(|mgr| {
        mgr.active()
            && mgr
                .registration
                .borrow()
                .as_ref()
                .is_some_and(|r| r.features.window_effects)
    })
}

/// Offers an effect to the shell; `Some(id)` when it took it.
fn offer(kind: WindowEffectKind, windows: &[WindowSp], from: Rect, to: Rect) -> Option<EffectId> {
    offer_with(kind, windows, from, to, |_, _| {})
}

/// [`offer`], with `register` run on the state when the effect is
/// registered (before the call, undone when the shell declines).
fn offer_with(
    kind: WindowEffectKind,
    windows: &[WindowSp],
    from: Rect,
    to: Rect,
    register: impl FnOnce(&mut Transforms, u64),
) -> Option<EffectId> {
    if !shell_takes_effects() || isolation::in_shell_call() {
        return None;
    }
    let ids: Vec<WindowId> = windows.iter().map(window_id).collect();
    let id = with_transforms(|s| {
        s.next_effect += 1;
        let id = s.next_effect;
        // Registered before the call: the shell may finish it at once.
        s.effects.insert(
            id,
            TakenEffect {
                kind,
                windows: ids.clone(),
            },
        );
        register(s, id);
        id
    });
    let mut effect = WindowEffect::new(EffectId(id), kind, ids);
    effect.from = from;
    effect.to = to;
    let decision = isolation::call_shell(|shell| shell.window_effect(&effect));
    if decision == Some(EffectDecision::Take) {
        Some(EffectId(id))
    } else {
        let removed = with_transforms(|s| {
            s.unmaps.retain(|_, hold| hold.effect != id);
            s.effects.remove(&id)
        });
        drop(removed);
        None
    }
}

/// Ends a window's animation of position, size and opacity at once (the
/// shell animates it instead).
fn warp_window(window: &WindowSp) {
    let geometric = &window.geometric;
    geometric
        .real_position
        .pin()
        .set_value_and_warp(geometric.real_position.pin().goal());
    geometric
        .real_size
        .pin()
        .set_value_and_warp(geometric.real_size.pin().goal());
    for kind in [
        WindowAlpha::Fade,
        WindowAlpha::Fullscreen,
        WindowAlpha::Layout,
    ] {
        if let Some(alpha) = window.presentation().alpha(kind).try_pin() {
            alpha.set_value_and_warp(alpha.goal());
        }
    }
    damage_window(window);
}

/// Ends a workspace's switch animation at once.
fn warp_workspace(workspace: &WorkspaceSp) {
    if !workspace.valid() {
        return;
    }
    if let Some(offset) = workspace.render_offset.try_pin() {
        offset.set_value_and_warp(offset.goal());
    }
    if let Some(alpha) = workspace.alpha.try_pin() {
        alpha.set_value_and_warp(alpha.goal());
    }
}

/// The window's box where it goes (the goals of its animation).
fn goal_rect(window: &WindowSp) -> Rect {
    let pos = window.geometric.real_position.pin().goal();
    let size = window.geometric.real_size.pin().goal();
    rect(&CBox::new(pos.x, pos.y, size.x, size.y))
}

/// The window's box where it is now.
fn current_rect(window: &WindowSp) -> Rect {
    let pos = window.geometric.real_position.pin().value();
    let size = window.geometric.real_size.pin().value();
    rect(&CBox::new(pos.x, pos.y, size.x, size.y))
}

/// A window mapped.
fn window_opened(window: &WindowSp) {
    if !window.valid() || crate::kiosk::kiosk_manager::is_kiosk_window(window) {
        return;
    }
    remember_fullscreen(window);
    let to = goal_rect(window);
    if offer(WindowEffectKind::Map, std::slice::from_ref(window), to, to).is_some() {
        warp_window(window);
    }
}

/// A window unmaps (its close event, before its fadeout is made): the
/// unmap effect. Taken, the fadeout made next is held until the shell
/// finishes the effect (`window_fadeout_created`).
fn window_closed(window: &WindowSp) {
    if !window.valid() || crate::kiosk::kiosk_manager::is_kiosk_window(window) {
        return;
    }
    let id = window_id(window);
    // A hold left from an earlier unmap under this id (the shell never
    // finished it) gives way to this one.
    let earlier = with_transforms(|s| {
        s.fullscreen.remove(&id);
        s.unmaps.remove(&id)
    });
    release_unmaps(earlier.map(|hold| (id, hold)).into_iter().collect());
    let from = current_rect(window);
    let weak = window.downgrade();
    offer_with(
        WindowEffectKind::Unmap,
        std::slice::from_ref(window),
        from,
        from,
        |s, effect| {
            // Before the call: the shell may set the window's transform in it.
            s.unmaps.insert(
                id,
                UnmapHold {
                    effect,
                    window: weak,
                    fadeout: Wp::null(),
                    transform: None,
                },
            );
        },
    );
}

/// The fullscreen and maximized state of a window.
fn fullscreen_state(window: &WindowSp) -> (bool, bool) {
    let modes = fullscreen_controller().get_fullscreen_modes(window);
    (
        modes.internal == FullscreenMode::Fullscreen,
        modes.internal == FullscreenMode::Maximized,
    )
}

fn remember_fullscreen(window: &WindowSp) {
    let state = fullscreen_state(window);
    with_transforms(|s| s.fullscreen.insert(window_id(window), state));
}

/// A window's fullscreen mode changed.
fn window_fullscreen(window: &WindowSp) {
    if !window.valid() || crate::kiosk::kiosk_manager::is_kiosk_window(window) {
        return;
    }
    let id = window_id(window);
    let now = fullscreen_state(window);
    let before = with_transforms(|s| s.fullscreen.insert(id, now)).unwrap_or_default();
    let kind = if now.0 != before.0 {
        if now.0 {
            WindowEffectKind::Fullscreen
        } else {
            WindowEffectKind::Unfullscreen
        }
    } else if now.1 != before.1 {
        if now.1 {
            WindowEffectKind::Maximize
        } else {
            WindowEffectKind::Unmaximize
        }
    } else {
        return;
    };
    if offer(
        kind,
        std::slice::from_ref(window),
        current_rect(window),
        goal_rect(window),
    )
    .is_some()
    {
        warp_window(window);
    }
}

/// A window was minimized or restored.
fn window_minimized(window: &WindowSp, minimized: bool) {
    if !window.valid() || crate::kiosk::kiosk_manager::is_kiosk_window(window) {
        return;
    }
    let kind = if minimized {
        WindowEffectKind::Minimize
    } else {
        WindowEffectKind::Unminimize
    };
    if offer(
        kind,
        std::slice::from_ref(window),
        current_rect(window),
        goal_rect(window),
    )
    .is_some()
    {
        warp_window(window);
    }
}

/// An output shows another workspace.
fn workspace_activated(workspace: &WorkspaceSp) {
    if !workspace.valid() {
        return;
    }
    let monitor = workspace.monitor.lock();
    if !monitor.valid() || crate::kiosk::kiosk_manager::is_kiosk_output(&monitor) {
        return;
    }
    let previous = with_transforms(|s| {
        s.active_workspaces
            .insert(monitor.id.get(), workspace.downgrade())
    })
    .map(|w| w.lock());
    let Some(previous) = previous.filter(|w| w.valid()) else {
        return;
    };
    if previous == *workspace
        || workspace.type_() == WorkspaceType::Special
        || previous.type_() == WorkspaceType::Special
    {
        return;
    }
    let windows: Vec<WindowSp> = model::mapped_windows()
        .into_iter()
        .filter(|w| {
            let ws = w.workspace.get();
            ws == previous || ws == *workspace
        })
        .collect();
    let kind = WindowEffectKind::WorkspaceSwitch {
        from: workspace_id(&previous),
        to: workspace_id(workspace),
    };
    if offer(kind, &windows, Rect::default(), Rect::default()).is_some() {
        warp_workspace(&previous);
        warp_workspace(workspace);
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_monitor(&monitor);
        }
    }
}

/// Starts offering window effects (with the shell's registration).
pub(crate) fn install_effect_offering() {
    let ev = &bus().events;
    let mut listeners = vec![
        // After the map started the window's animations (the open and fade-in
        // animations),
        // and after `Event::WindowOpened` told the shell of the window.
        ev.window.open_late.listen(|w: &WindowSp| window_opened(w)),
        ev.window
            .fullscreen
            .listen(|w: &WindowSp| window_fullscreen(w)),
        // After `Event::WindowClosed` (event forwarding listens first), before
        // the window's fadeout is made.
        ev.window.close.listen(|w: &WindowSp| window_closed(w)),
    ];
    listeners.push(
        ev.window
            .minimize
            .listen(|(w, minimized): &(WindowSp, bool)| window_minimized(w, *minimized)),
    );
    listeners.push(
        ev.workspace
            .active
            .listen(|w: &WorkspaceSp| workspace_activated(w)),
    );
    let active: BTreeMap<i64, WorkspaceWp> = monitor_state()
        .monitors()
        .iter()
        .filter_map(|m| {
            let ws = m.active_workspace.get();
            ws.valid().then(|| (m.id.get(), ws.downgrade()))
        })
        .collect();
    let fullscreen: BTreeMap<WindowId, (bool, bool)> = model::mapped_windows()
        .iter()
        .map(|w| (window_id(w), fullscreen_state(w)))
        .collect();
    let old = with_transforms(|s| {
        s.active_workspaces = active;
        s.fullscreen = fullscreen;
        std::mem::replace(&mut s.listeners, listeners)
    });
    drop(old);
}

/// Stops offering window effects (the shell is unregistered for good).
pub(crate) fn remove_effect_offering() {
    let old = with_transforms(|s| {
        s.active_workspaces.clear();
        s.fullscreen.clear();
        std::mem::take(&mut s.listeners)
    });
    drop(old);
}
