// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Popup opacity probe. The scenario client maps a toplevel with two sibling
// popups (64x48 and 96x48, zero-filled opaque buffers). The probe sets the
// fade variables of the window, its workspace and both popups to known
// values, renders the window with the renderer's own entry point
// (Renderer::render_window) into a private offscreen framebuffer, reads the
// pixels back and compares the alpha channel at known places with the value
// the fades must multiply to:
//
//   toplevel:  parent fade * alpha
//   popup 1:   parent fade * 0.4 * alpha  (over the toplevel in mode ALL)
//   popup 2:   parent fade * 0.8 * alpha
//
// where alpha is the window's active alpha (0.75). The pass elements the
// renderer queues are private to the render pass, so the drawn result is
// what is observable; a popup that inherited the wrong fade, was drawn in the
// wrong pass mode, leaked into the wrong pass or was placed at the wrong
// position shows up as a wrong alpha at the sampled pixel.
//
// Presentation modes (the optional last argument):
//   (omitted)  the window's live presentation, drawn at the monitor origin
//   normal     the live presentation with a workspace alpha of 0.25 and a
//              floating offset of (7, 11)
//   none       no workspace presentation at all (workspace state ignored)
//   custom     a presentation of its own: alpha 0.6, offset (37, 23)
//   isolated-windows-window-offset, isolated-shell-window-offset
//              the workspace scene modes, which ignore the workspace's
//              alpha and offset and apply the window's fullscreen (0.6) and
//              layout (0.8) fades
// The two `isolated-*-workspace-offset` modes use a floating offset whose
// source is the workspace, which HyperWM only sets while a workspace slides
// (the window presentation's workspace animation update). The probe lets the
// compositor produce it the same way: the window is made floating when it is
// tiled, moved past the monitor's bottom edge, and the workspace's slide
// offset is set to half the monitor height, so the update yields a non-zero
// offset with the workspace as its source; everything is put back
// afterwards. The isolated scene must drop that offset, which the resolved
// presentation and the sampled pixels show. The "workspace offset is
// animating" flag of the slide state is crate-private, so the isolated modes
// check that the workspace's offset value and alpha are dropped, not the
// flag.
//
// With a parent fade of zero the drawn result is empty: the check then
// proves that nothing is drawn, but cannot prove that popup elements were
// still queued.

use std::cell::RefCell;

use hyperwm_compositor::animation::animation_manager;
use hyperwm_compositor::config::shared::animation::animation_tree::animation_tree;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp};
use hyperwm_compositor::desktop::view::focusable::focusable::IFocusable;
use hyperwm_compositor::desktop::view::popup::{Popup, PopupAlpha};
use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::desktop::view::view::IView;
use hyperwm_compositor::desktop::view::window::floating_offset::FloatingOffsetSource;
use hyperwm_compositor::desktop::view::window::window::WindowAlpha;
use hyperwm_compositor::helpers::animated_variable::AVarDamagePolicy;
use hyperwm_compositor::helpers::cm::color_management::default_srgb_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::protocols::types::buffer::{CompositorBufferReference, ICompositorBuffer};
use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::renderer::{G_RENDERER, Renderer};
use hyperwm_compositor::render::scene::scene_selection::SceneMode;
use hyperwm_compositor::render::scene_resources::{SceneBufferDescription, SceneResources};
use hyperwm_compositor::render::types::{RenderMode, RenderOptions, RenderPassMode};
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_compositor::workspace::presentation::workspace_presentable::WorkspacePresentable;
use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Sp, Up, make_shared, make_unique};
use hyperwm_utils::upcast;

use crate::offscreen::PixelBuffer;
use crate::scene::window_by_class;
use crate::{Args, Reply, ok};

/// The widths of the two sibling popups, which identify them.
const POPUP_WIDTHS: [f64; 2] = [64.0, 96.0];
/// The fade each popup variable is set to.
const POPUP_FADES: [f32; 2] = [0.4, 0.8];
/// The active alpha every surface is drawn with.
const ACTIVE_ALPHA: f32 = 0.75;
/// The workspace alpha of the `normal` presentation.
const NORMAL_WORKSPACE_ALPHA: f32 = 0.25;
/// The window's own offset of the presentation modes.
const WINDOW_OFFSET: Vector2D = Vector2D { x: 7.0, y: 11.0 };

// The verdict of the last armed check: `None` before the first arm.
thread_local! {
    static VERDICT: RefCell<Option<Reply>> = const { RefCell::new(None) };
}

/// Actions that put the fixture back, run in reverse order when dropped.
#[derive(Default)]
struct Restore(Vec<Box<dyn FnOnce()>>);

impl Restore {
    /// Sets a variable with `set` and registers putting `old` back.
    fn change<T: Copy + 'static>(&mut self, set: impl Fn(T) + 'static, old: T, value: T) {
        set(value);
        self.0.push(Box::new(move || set(old)));
    }
}

impl Drop for Restore {
    fn drop(&mut self) {
        while let Some(action) = self.0.pop() {
            action();
        }
    }
}

/// The mapped popups of `window`, ordered by surface width.
fn popups_of(window: &WindowSp) -> Vec<Sp<Popup>> {
    let head =
        hyperwm_compositor::desktop::view::surface_tree::popup_owner::IPopupOwner::popup_head(
            &**window,
        );
    let mut popups = Vec::new();
    head.breadthfirst(&mut |popup| {
        if popup.parent().valid() {
            popups.push(popup);
        }
    });
    popups.sort_by(|a, b| {
        let width = |p: &Sp<Popup>| p.wl_surface().resource().current.borrow().size.x;
        width(a).total_cmp(&width(b))
    });
    popups
}

/// The presentation modes the probe implements.
fn known_mode(mode: &str) -> Result<(), String> {
    match mode {
        ""
        | "normal"
        | "none"
        | "custom"
        | "isolated-windows-window-offset"
        | "isolated-windows-workspace-offset"
        | "isolated-shell-window-offset"
        | "isolated-shell-workspace-offset" => Ok(()),
        _ => Err("Invalid workspace presentation mode".to_string()),
    }
}

/// What a probe renders and where the verdict looks.
struct Case {
    class: String,
    parent_fade: f32,
    popup_only: bool,
    redirected: bool,
    mode: String,
}

/// The alpha (0..=255) expected at a pixel covered by the toplevel with
/// `main` alpha and, on top of it, by a popup with `popup` alpha, both as
/// fractions: the result of the source-over blend of two black surfaces.
fn over(popup: f64, main: f64) -> f64 {
    popup + main * (1.0 - popup)
}

/// Reads the alpha channel of pixel (x, y) of an ARGB8888 buffer.
fn alpha_at(pixels: &[u8], width: usize, x: i64, y: i64) -> Option<u8> {
    if x < 0 || y < 0 {
        return None;
    }
    pixels
        .get((y as usize * width + x as usize) * 4 + 3)
        .copied()
}

/// Renders the window with its popups once and checks the alpha at the
/// centres of the popups and at a point of the toplevel without popups.
fn run(case: &Case) -> Result<(), String> {
    let window = window_by_class(&case.class);
    if !window.valid()
        || !window.mapped()
        || !window.monitor.get().valid()
        || !window.workspace.get().valid()
        || !window.wl_surface().resource().valid()
        || !window
            .wl_surface()
            .resource()
            .current
            .borrow()
            .texture
            .valid()
    {
        return Err("Waiting for popup-render parent and two mapped popups".to_string());
    }
    let popups = popups_of(&window);
    if popups.len() != 2 {
        return Err(format!(
            "Waiting for popup-render parent and two mapped popups: {} popups",
            popups.len()
        ));
    }
    for (index, popup) in popups.iter().enumerate() {
        let resource = popup.wl_surface().resource();
        if !popup.mapped()
            || !popup.accepts_input()
            || !resource.valid()
            || !resource.current.borrow().texture.valid()
        {
            return Err("Waiting for popup-render: a popup sibling is not ready".to_string());
        }
        if resource.current.borrow().size.x != POPUP_WIDTHS[index] {
            return Err("Unexpected popup surface identities".to_string());
        }
    }
    let monitor: MonitorSp = window.monitor.get().lock();
    let workspace = window.workspace.get();
    let presentation = window.presentation();
    if presentation.alpha_container().is_being_animated()
        || workspace.alpha.pin().is_being_animated()
        || presentation.floating_offset() != Vector2D::default()
    {
        return Err("Waiting for popup-render: parent alpha must be settled at one".to_string());
    }

    let mode = case.mode.as_str();
    let check_presentation = !mode.is_empty();
    let isolated = mode.starts_with("isolated-");
    let workspace_sourced = mode.ends_with("-workspace-offset");
    let scene = if mode.starts_with("isolated-shell-") {
        SceneMode::WorkspaceWithShell
    } else {
        SceneMode::WorkspaceWindows
    };

    // The fades and offsets of the fixture. Every variable is put back when
    // `saved` goes out of scope.
    let window_fade = if case.parent_fade == 0.0 {
        1.0
    } else {
        case.parent_fade
    };
    let mut saved = Restore::default();
    let mut window_alpha = |kind: WindowAlpha, value: f32| {
        let window = window.clone();
        let old = window.presentation().alpha_value(kind);
        saved.change(
            move |v: f32| {
                window
                    .presentation()
                    .alpha(kind)
                    .pin()
                    .set_value_and_warp(v)
            },
            old,
            value,
        );
    };
    window_alpha(WindowAlpha::Fade, window_fade);
    window_alpha(WindowAlpha::Active, ACTIVE_ALPHA);
    if isolated {
        window_alpha(WindowAlpha::Fullscreen, 0.6);
        window_alpha(WindowAlpha::Layout, 0.8);
    }
    // The workspace's alpha: zero when the parent fade is zero, the value of
    // the presentation mode otherwise (the isolated scenes must ignore it).
    let workspace_alpha = if case.parent_fade == 0.0 {
        0.0
    } else if check_presentation {
        NORMAL_WORKSPACE_ALPHA
    } else {
        1.0
    };
    {
        let workspace = workspace.clone();
        let old = workspace.alpha.pin().value();
        saved.change(
            move |v: f32| workspace.alpha.pin().set_value_and_warp(v),
            old,
            workspace_alpha,
        );
    }
    for (popup, fade) in popups.iter().zip(POPUP_FADES) {
        let popup = popup.clone();
        let old = IAlphaModifiable::alpha(&*popup)
            .get(PopupAlpha::Fade as u8)
            .pin()
            .value();
        saved.change(
            move |v: f32| {
                IAlphaModifiable::alpha(&*popup)
                    .get(PopupAlpha::Fade as u8)
                    .pin()
                    .set_value_and_warp(v)
            },
            old,
            fade,
        );
    }
    let old_render_offset = workspace.render_offset.pin().value();
    if isolated {
        // The slide state of the workspace that the isolated scene drops.
        // A workspace-sourced floating offset needs a slide that is large
        // enough to move a window that crosses the monitor edge.
        let slide = if workspace_sourced {
            Vector2D::new(0.0, monitor.size.get().y / 2.0)
        } else {
            Vector2D::new(37.0, 23.0)
        };
        let workspace = workspace.clone();
        saved.change(
            move |v: Vector2D| workspace.render_offset.pin().set_value_and_warp(v),
            old_render_offset,
            slide,
        );
    }
    let _floating = if workspace_sourced {
        Some(slide_window_over_edge(&window, &monitor)?)
    } else if check_presentation {
        window.presentation().set_floating_offset(WINDOW_OFFSET);
        Some(FloatingOffsetGuard::plain(window.clone()))
    } else {
        None
    };

    // A presentation of its own for `custom`.
    let custom: Sp<WorkspacePresentable> = if mode == "custom" {
        let presentable = make_shared(WorkspacePresentable::new());
        let config = animation_tree()
            .pin()
            .get_animation_property_config("workspacesIn");
        animation_manager::mgr().pin().create_animation(
            &Vector2D::new(37.0, 23.0),
            &presentable.render_offset,
            config.clone(),
            AVarDamagePolicy::None,
        );
        animation_manager::mgr().pin().create_animation(
            &0.6f32,
            &presentable.alpha,
            config,
            AVarDamagePolicy::None,
        );
        presentable
    } else {
        Sp::null()
    };

    let resolved: WindowRenderPresentation = match mode {
        "none" => presentation.render_presentation_for(&Sp::null()),
        "custom" => presentation.render_presentation_for(&custom),
        m if m.starts_with("isolated-") => presentation.render_presentation_mode(scene),
        _ => presentation.render_presentation(),
    };

    // What the fades must multiply to, derived from the fixture values.
    let presentation_alpha = match mode {
        "normal" => NORMAL_WORKSPACE_ALPHA,
        "none" => 1.0,
        "custom" => 0.6,
        _ => 1.0,
    };
    let parent_fade = if isolated {
        window_fade * 0.6 * 0.8
    } else if check_presentation {
        window_fade * presentation_alpha
    } else {
        case.parent_fade
    };
    let expected_offset = if workspace_sourced {
        // The isolated scene drops an offset that comes from the workspace.
        Vector2D::default()
    } else if isolated {
        WINDOW_OFFSET
    } else if mode == "none" {
        Vector2D::default()
    } else if mode == "custom" {
        Vector2D::new(37.0, 23.0) + WINDOW_OFFSET
    } else if check_presentation {
        old_render_offset + WINDOW_OFFSET
    } else {
        Vector2D::default()
    };
    if isolated
        && (resolved.workspace_offset != Vector2D::default()
            || resolved.workspace_alpha != 1.0
            || !resolved.alpha_visible
            || resolved.floating_offset != expected_offset)
    {
        return Err(
            "Isolated presentation retained workspace transition state or lost the window \
             offset/visibility"
                .to_string(),
        );
    }

    // Render offscreen.
    let renderer = G_RENDERER
        .try_pin()
        .ok_or_else(|| "The renderer does not exist".to_string())?;
    if renderer.context.active() {
        return Err("Waiting for popup-render: a frame is being rendered".to_string());
    }
    let size = monitor.transformed_size.get();
    let width = size.x as usize;
    let buffer = PixelBuffer::new(size);
    let framebuffer = renderer.create_fb("popup opacity probe");
    if !framebuffer.valid() || !framebuffer.alloc(size.x as i32, size.y as i32, DRM_FORMAT_ARGB8888)
    {
        return Err("Could not allocate the probe framebuffer".to_string());
    }
    framebuffer.set_image_description(default_srgb_image_description());
    let options = RenderOptions {
        scene_resources: make_shared(SceneResources::new_isolated(
            renderer.create_fb("popup opacity probe blur"),
            Some(SceneBufferDescription {
                format: DRM_FORMAT_ARGB8888,
                image_description: default_srgb_image_description(),
            }),
        )),
        ..RenderOptions::default()
    };
    let mut damage = Region::from_box(&hyperwm_utils::math::CBox::new(0.0, 0.0, size.x, size.y));
    if !renderer.begin_render(
        &monitor,
        &mut damage,
        RenderMode::FullFake,
        Sp::null(),
        framebuffer.clone(),
        true,
        &options,
        None,
    ) {
        return Err("Could not begin the offscreen render".to_string());
    }
    let context = &renderer.context;
    context.rendering_snapshot.set(true);
    renderer.draw_clear(
        context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
        },
        &Region::default(),
    );

    let root_before_empty = context.pass.empty();
    let previous: Up<RenderPass> = make_unique(RenderPass::default());
    let redirected: Up<RenderPass> = make_unique(RenderPass::default());
    {
        // The outer guard routes to a pass of its own when redirected, so the
        // inner redirect has a pass to restore.
        let _outer = Renderer::redirect_pass(
            context,
            if case.redirected {
                previous.downgrade()
            } else {
                Default::default()
            },
        );
        let _inner = Renderer::redirect_pass(
            context,
            if case.redirected {
                redirected.downgrade()
            } else {
                Default::default()
            },
        );
        renderer.render_window(
            context,
            &window,
            &monitor,
            &resolved,
            &steady_now(),
            false,
            if case.popup_only {
                RenderPassMode::Popup
            } else {
                RenderPassMode::All
            },
            !check_presentation,
            false,
        );
    }
    let mut problems = Vec::new();
    if case.redirected {
        if !root_before_empty || !context.pass.empty() || !previous.empty() {
            problems.push("Pass leakage into the root or the previous pass".to_string());
        }
        if redirected.empty() {
            problems.push("Nothing was routed to the redirected pass".to_string());
        }
        redirected.render(context, &damage);
    }
    renderer.end_render(None);
    context.rendering_snapshot.set(false);

    let reference = CompositorBufferReference::new(upcast!(buffer.clone(), dyn ICompositorBuffer));
    if !framebuffer.read_pixels(reference, 0, 0, 0, 0) {
        return Err("The framebuffer read-back failed".to_string());
    }
    let pixels = buffer.pixels.borrow();

    // The toplevel's origin and the offset of the popup tree.
    let monitor_position = monitor.position.get();
    let origin = if check_presentation {
        window.position(GeometricValueType::Current) + expected_offset
    } else {
        monitor_position
    };
    let window_geometry = window.backend().geometry().box_.pos();
    let main_alpha = f64::from(parent_fade * ACTIVE_ALPHA);
    // The toplevel surface is drawn at its own size (the client committed
    // 320x240 into a larger window), popups sit in its upper part.
    let main_size = window.wl_surface().resource().current.borrow().size;
    let fractions = [
        f64::from(parent_fade * POPUP_FADES[0] * ACTIVE_ALPHA),
        f64::from(parent_fade * POPUP_FADES[1] * ACTIVE_ALPHA),
    ];
    let main_shown = if case.popup_only { 0.0 } else { main_alpha };
    let mut samples: Vec<(String, Vector2D, f64)> = Vec::new();
    for (index, popup) in popups.iter().enumerate() {
        let relative = popup.coords_relative_to_parent();
        let width = POPUP_WIDTHS[index];
        let centre = origin - window_geometry + relative + Vector2D::new(width / 2.0, 24.0);
        samples.push((
            format!("popup {} ({}px wide)", index + 1, width),
            centre,
            over(fractions[index], main_shown),
        ));
    }
    samples.push((
        "toplevel without popups".to_string(),
        origin + Vector2D::new(main_size.x / 2.0, main_size.y * 0.75),
        main_shown,
    ));
    for (name, point, fraction) in samples {
        let actual = alpha_at(
            &pixels,
            width,
            (point.x - monitor_position.x).round() as i64,
            (point.y - monitor_position.y).round() as i64,
        );
        let expected = (fraction * 255.0).round();
        match actual {
            Some(actual) if (f64::from(actual) - expected).abs() <= 3.0 => {}
            Some(actual) => problems.push(format!(
                "{name}: alpha {actual} at ({:.0}, {:.0}), expected {expected} (fade {fraction:.3})",
                point.x, point.y
            )),
            None => problems.push(format!(
                "{name}: sample ({:.0}, {:.0}) is outside the monitor",
                point.x, point.y
            )),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// Puts the window back when dropped: its floating offset cleared, and the
/// layout state a workspace-sourced offset needed undone.
struct FloatingOffsetGuard {
    window: WindowSp,
    /// The window was tiled and was made floating: toggle it back.
    toggled: bool,
    /// How far a window that was floating already was moved.
    moved: Vector2D,
}

impl FloatingOffsetGuard {
    /// A guard that only clears the offset.
    fn plain(window: WindowSp) -> Self {
        FloatingOffsetGuard {
            window,
            toggled: false,
            moved: Vector2D::default(),
        }
    }
}

impl Drop for FloatingOffsetGuard {
    fn drop(&mut self) {
        self.window.presentation().clear_floating_offset();
        let workspace = self.window.workspace.get();
        if !workspace.valid() {
            return;
        }
        let space = workspace.space();
        let target = upcast!(self.window.window_target(), dyn ITarget);
        if self.toggled {
            space.toggle_target_floating(target);
        } else if self.moved != Vector2D::default() {
            space.move_target(-self.moved, target.clone());
            target.warp_position_size();
        }
        self.window.presentation().clear_floating_offset();
    }
}

/// How far past the monitor's bottom edge the window is moved.
const EDGE_OVERFLOW: f64 = 24.0;

/// Produces a floating offset whose source is the workspace the way a
/// workspace slide does: the window is floating, crosses the monitor's right
/// edge, and the workspace's render offset is non-zero when the window
/// presentation's workspace animation update runs. Fails when the update did
/// not yield a non-zero offset sourced by the workspace.
fn slide_window_over_edge(
    window: &WindowSp,
    monitor: &MonitorSp,
) -> Result<FloatingOffsetGuard, String> {
    let workspace = window.workspace.get();
    let space = workspace.space();
    if !space.valid() {
        return Err("Waiting for popup-render: the workspace has no layout space".to_string());
    }
    let target = upcast!(window.window_target(), dyn ITarget);
    let mut guard = FloatingOffsetGuard::plain(window.clone());
    if !window.is_floating() {
        // The floating geometry differs from the tiled one, but the client
        // only learns of a new size after a round trip the probe cannot
        // wait for, and the renderer scales a smaller surface by the ratio
        // of the window's size to the size the client was last configured
        // to. The window therefore keeps the geometry it had while tiled.
        let tiled = target.position();
        space.toggle_target_floating(target.clone());
        guard.toggled = true;
        if !window.is_floating() {
            return Err("The window did not become floating".to_string());
        }
        space.set_target_geom(tiled, target.clone());
        // The new geometry is animated: warp so it is the final one.
        target.warp_position_size();
    }
    let bounds = window.get_full_window_bounding_box();
    let position = monitor.position.get();
    let size = monitor.size.get();
    let delta = Vector2D::new(
        0.0,
        position.y + size.y - (bounds.y + bounds.h) + EDGE_OVERFLOW,
    );
    space.move_target(delta, target.clone());
    // The move is animated: warp so the geometry is the final one.
    target.warp_position_size();
    if !guard.toggled {
        guard.moved = delta;
    }
    window.presentation().on_workspace_anim_update();
    let presentation = window.presentation();
    if presentation.floating_offset_source() != FloatingOffsetSource::Workspace
        || presentation.floating_offset() == Vector2D::default()
    {
        let after = window.get_full_window_bounding_box();
        return Err(format!(
            "No workspace-sourced floating offset: {:?} from {:?}; box before {:?} after {:?}, delta {:?}, slide {:?}, floating {}",
            presentation.floating_offset(),
            presentation.floating_offset_source(),
            (bounds.x, bounds.y, bounds.w, bounds.h),
            (after.x, after.y, after.w, after.h),
            delta,
            workspace.render_offset.pin().value(),
            window.is_floating(),
        ));
    }
    Ok(guard)
}

/// `arm_popup_opacity <class> <parent fade> <popup only> [redirected]
/// [presentation mode]`: renders the window and checks the popups' alpha (see
/// the header). The reply is `ok` once the check could run; its verdict is
/// `check_popup_opacity`'s reply. A fixture that is not ready yet replies
/// with the reason (starting with `Waiting`).
pub fn arm(args: &Args) -> Reply {
    super::render::require_render()?;
    let class = args.str(0)?.to_string();
    let parent_fade: f32 = args.num(1)?;
    let popup_only = args.bool(2)?;
    let redirected = args.opt_bool(3)?.unwrap_or(false);
    let mode = args.opt_str(4).unwrap_or("").to_string();
    if !parent_fade.is_finite() || !(0.0..=1.0).contains(&parent_fade) {
        return Err("Invalid parent fade".to_string());
    }
    VERDICT.with(|v| *v.borrow_mut() = None);
    known_mode(&mode)?;
    let case = Case {
        class,
        parent_fade,
        popup_only,
        redirected,
        mode,
    };
    match run(&case) {
        Err(error) if error.starts_with("Waiting") => Err(error),
        verdict => {
            VERDICT.with(|v| *v.borrow_mut() = Some(verdict.map(|()| "ok".to_string())));
            ok()
        }
    }
}

/// `check_popup_opacity`: the verdict of the last armed check.
pub fn check(_args: &Args) -> Reply {
    super::render::require_render()?;
    VERDICT.with(|v| match v.borrow().as_ref() {
        None => Err("Popup opacity probe is not armed".to_string()),
        Some(verdict) => verdict.clone(),
    })
}

/// `reset_popup_opacity`: forgets the verdict.
pub fn reset(_args: &Args) -> Reply {
    super::render::require_render()?;
    VERDICT.with(|v| *v.borrow_mut() = None);
    ok()
}
