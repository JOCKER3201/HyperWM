// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Frame probes. Every one of them needs headless outputs that render frames;
// without them (render_available() false) each replies `render unavailable`.
//
// The monitor render recorder listens to the renderer's stage events for one
// monitor and keeps the stages of the first complete frame after the output
// was damaged. Its workspace background form runs, at the start of the next
// frame of that monitor, the renderer's workspace scene into a pass of its
// own and checks the stages emitted, the single clear element queued before
// the wallpaper stage, and the isolation of a private scene resource cache:
// its allocation, its read-only render context, the work buffers that
// context borrows (a pooled buffer with a mirror texture attached comes back
// detached and the texture survives) and the blur texture it serves. What
// stays unchecked are the pass elements' own fields (private to the pass).
// The popup opacity probe lives in popup_render.rs and the cursor probes in
// cursor_render.rs.

use std::cell::RefCell;

use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp};
use hyperwm_compositor::event::event_bus::{RenderStageEvent, bus};
use hyperwm_compositor::shared_defs::RenderStage;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_utils::math::box_::CBox;
use hyperwm_utils::signal::ListenerHandle;

use crate::{Args, Reply, ok};
use hyperwm_compositor::config::config_value::ConfigValue;
use hyperwm_compositor::config::shared::types::Integer;
use hyperwm_compositor::desktop::desktop_types::WorkspaceSp;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::helpers::cm::color_management::default_srgb_image_description;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::renderer::{G_RENDERER, Renderer};
use hyperwm_compositor::render::scene_resources::{SceneBufferDescription, SceneResources};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::vector2d::Vector2D;
use hyperwm_utils::memory::{Sp, Up, Wp, make_shared, make_unique};

/// The reply of every frame probe when outputs do not render.
const UNAVAILABLE: &str = "render unavailable";

pub(crate) fn require_render() -> Result<(), String> {
    if hyperwm_acceptance_launch::render_available() {
        Ok(())
    } else {
        Err(UNAVAILABLE.to_string())
    }
}

/// The stages recorded for one monitor.
struct Recording {
    monitor: MonitorWp,
    stages: Vec<RenderStage>,
    complete: bool,
    /// The workspace background form: whether the probe renders with the
    /// active workspace, and its verdict once it ran.
    background: Option<bool>,
    result: Option<Reply>,
    _listener: ListenerHandle,
}

thread_local! {
    static RECORDING: RefCell<Option<Recording>> = const { RefCell::new(None) };
}

fn stage_name(stage: RenderStage) -> &'static str {
    match stage {
        RenderStage::Pre => "PRE",
        RenderStage::Begin => "BEGIN",
        RenderStage::PostWallpaper => "POST_WALLPAPER",
        RenderStage::PreWindows => "PRE_WINDOWS",
        RenderStage::PostWindows => "POST_WINDOWS",
        RenderStage::LastMoment => "LAST_MOMENT",
        RenderStage::Post => "POST",
        RenderStage::PostMirror => "POST_MIRROR",
        RenderStage::PreWindow => "PRE_WINDOW",
        RenderStage::PostWindow => "POST_WINDOW",
    }
}

fn describe(stages: &[RenderStage]) -> String {
    stages
        .iter()
        .map(|s| stage_name(*s))
        .collect::<Vec<_>>()
        .join(" -> ")
}

/// The state of a running workspace background probe: the pass it renders
/// into and what the stage listener saw while it ran.
struct BackgroundRun {
    pass: Wp<RenderPass>,
    stages: Vec<RenderStage>,
    /// Whether exactly one element was queued when the wallpaper stage
    /// came (the clear that precedes the wallpaper).
    background_before_event: bool,
}

thread_local! {
    static BACKGROUND_RUN: RefCell<Option<BackgroundRun>> = const { RefCell::new(None) };
}

/// The stage listener of the monitor render recorder.
fn on_stage(event: &RenderStageEvent) {
    // Stages emitted by the probe's own render are collected separately.
    let nested = BACKGROUND_RUN.with(|run| {
        let mut run = run.borrow_mut();
        let Some(run) = run.as_mut() else {
            return false;
        };
        run.stages.push(event.stage);
        if event.stage == RenderStage::PostWallpaper {
            run.background_before_event &= run.pass.pin().single();
        }
        true
    });
    if nested {
        return;
    }

    enum Action {
        None,
        Background(MonitorSp, bool),
    }
    let action = RECORDING.with(|r| {
        let mut r = r.borrow_mut();
        let Some(rec) = r.as_mut() else {
            return Action::None;
        };
        if rec.complete || rec.monitor.expired() || event.monitor != rec.monitor.lock() {
            return Action::None;
        }
        if let Some(with_workspace) = rec.background {
            if event.stage == RenderStage::Begin && event.context {
                rec.complete = true;
                return Action::Background(rec.monitor.lock(), with_workspace);
            }
            return Action::None;
        }
        rec.stages.push(event.stage);
        // The first complete frame is kept: a later frame cannot hide a
        // wrong route.
        rec.complete = event.stage == RenderStage::Post;
        Action::None
    });
    if let Action::Background(monitor, with_workspace) = action {
        let result = probe_workspace_background(&monitor, with_workspace);
        RECORDING.with(|r| {
            if let Some(rec) = r.borrow_mut().as_mut() {
                rec.result = Some(result);
            }
        });
    }
}

/// The monitor's own blur cache state, which a private cache must not touch.
fn monitor_cache_state(monitor: &MonitorSp) -> (bool, bool) {
    (
        monitor.blur_fb_dirty.get(),
        monitor.blur_fb_should_render.get(),
    )
}

/// A private scene resource cache is isolated from the monitor's: unprepared
/// it has no texture and cannot precompute blur; prepared it owns a
/// framebuffer of the monitor's size and format that is not the monitor's,
/// starts dirty and not queued, and once its pre-blur completed it is clean
/// and serves its own texture. The monitor's cache state is left alone.
fn probe_scene_resources(monitor: &MonitorSp) -> Result<(), String> {
    let renderer = G_RENDERER
        .try_pin()
        .ok_or_else(|| "The renderer does not exist".to_string())?;
    let before = monitor_cache_state(monitor);
    let size = monitor.transformed_size.get();
    let description = default_srgb_image_description();
    let owner = make_shared(SceneResources::new_isolated(
        renderer.create_fb("scene resources probe"),
        Some(SceneBufferDescription {
            format: DRM_FORMAT_ARGB8888,
            image_description: description.clone(),
        }),
    ));
    if owner.can_precompute_blur() || owner.blur_texture().valid() {
        return Err("Scene resources: unprepared private cache was readable or ready".to_string());
    }
    if !owner.prepare(&size, DRM_FORMAT_ARGB8888, description) {
        return Err("Scene resources: the private cache could not be prepared".to_string());
    }
    let own = owner.blur_framebuffer();
    let monitor_blur = monitor.resources().pin().blur_fb.clone();
    if !owner.can_precompute_blur()
        || !owner.blur_dirty()
        || owner.blur_queued()
        || !own.valid()
        || own == monitor_blur
        || own.framebuffer_base().size.get() != size
        || own.framebuffer_base().drm_format.get() != DRM_FORMAT_ARGB8888
    {
        return Err(
            "Scene resources: private allocation did not use the monitor's geometry and format"
                .to_string(),
        );
    }
    owner.set_blur_queued(true);
    owner.complete_pre_blur();
    if owner.blur_dirty()
        || owner.blur_queued()
        || owner.blur_texture() != own.get_texture()
        || !owner.blur_texture().valid()
    {
        return Err(
            "Scene resources: completed private cache did not serve its own texture".to_string(),
        );
    }
    probe_isolated_context(&renderer, monitor)?;
    if monitor_cache_state(monitor) != before {
        return Err("Scene resources: the monitor's cache state changed".to_string());
    }
    Ok(())
}

/// Detaches a disposable mirror texture from a work buffer when dropped.
struct DetachMirror {
    buffer: Wp<dyn IFramebuffer>,
    mirror: Sp<dyn ITexture>,
}

impl Drop for DetachMirror {
    fn drop(&mut self) {
        let buffer = self.buffer.lock();
        if buffer.valid() && buffer.get_mirror_texture() == self.mirror {
            buffer.disable_mirror();
        }
    }
}

/// The state of the caller's frame that a nested private context must leave
/// alone: whether a frame is active, the scene resources and framebuffers it
/// renders with, and its target size.
fn caller_state(
    renderer: &Renderer,
) -> (
    bool,
    Sp<SceneResources>,
    [Sp<dyn IFramebuffer>; 3],
    Vector2D,
) {
    let ctx = &renderer.context;
    let data = ctx.data.borrow();
    (
        ctx.active(),
        ctx.scene_resources(),
        [
            data.current_fb.clone(),
            data.main_fb.clone(),
            data.out_fb.clone(),
        ],
        data.fb_size,
    )
}

/// A render context of its own over a private scene resource cache: its
/// effects are read-only and timed by the frame, it has no blur texture until
/// the cache is prepared and its pre-blur completed, then it serves that
/// cache's texture and not the monitor's; work buffers it borrows are the
/// monitor's pooled ones with any mirror attachment detached (the mirror
/// texture itself survives), and the caller's frame is untouched. The
/// monitor's pool buffers must not be the caller's target, the blur
/// framebuffer or the monitor mirror.
fn probe_isolated_context(renderer: &Renderer, monitor: &MonitorSp) -> Result<(), String> {
    let before = caller_state(renderer);
    let resources = monitor.resources();
    let resources = resources.pin();
    let blur = resources.blur_fb.clone();
    let format = blur.framebuffer_base().drm_format.get();
    let description = blur.image_description();
    let monitor_size = monitor.transformed_size.get();

    let owner = make_shared(SceneResources::new_isolated(
        renderer.create_fb("scene resources context probe"),
        None,
    ));
    let isolated = RenderContext::new();
    if !isolated.begin(owner.clone())
        || !isolated.read_only_effects()
        || owner.can_precompute_blur()
        || renderer.get_blur_texture(&isolated).valid()
    {
        return Err("Scene resources: unprepared private cache was readable or ready".to_string());
    }
    {
        let mut data = isolated.data.borrow_mut();
        data.monitor = monitor.downgrade();
        data.fb_size = before.3;
    }
    if !resources.prepare_scene_resources(&owner)
        || !owner.can_precompute_blur()
        || !owner.blur_dirty()
        || owner.blur_queued()
        || renderer.get_blur_texture(&isolated).valid()
        || owner.blur_framebuffer() == blur
        || owner.blur_framebuffer().framebuffer_base().size.get() != monitor_size
        || owner.blur_framebuffer().framebuffer_base().drm_format.get() != format
        || owner.blur_framebuffer().image_description() != description
    {
        return Err(
            "Scene resources: private allocation/readiness did not use monitor geometry and format"
                .to_string(),
        );
    }

    for sized in [false, true] {
        let size = sized.then(|| Vector2D::new(37.0, 23.0));
        let scratch = match &size {
            Some(size) => resources.get_unused_work_buffer_size(size),
            None => resources.get_unused_work_buffer(),
        };
        let target = before.2[0].clone();
        if !scratch.valid()
            || !scratch.is_allocated()
            || scratch == target
            || scratch == blur
            || (resources.has_mirror_fb() && scratch == resources.mirror_fb())
        {
            return Err("Scene resources: no independent scratch framebuffer".to_string());
        }
        let buffer_size = scratch.framebuffer_base().size.get();
        let buffer_format = scratch.framebuffer_base().drm_format.get();
        let mirror = renderer.create_texture();
        mirror.allocate(&buffer_size, buffer_format);
        let borrowed = scratch.downgrade();
        let _detach = DetachMirror {
            buffer: borrowed.clone(),
            mirror: mirror.clone(),
        };
        scratch.enable_mirror(mirror.clone());
        if !scratch.is_allocated() || scratch.get_mirror_texture() != mirror {
            return Err("Scene resources: disposable mirror was not attached".to_string());
        }
        // The borrowed buffer is idle again once this reference is gone: the
        // weak identity must not keep it out of the pool.
        drop(scratch);
        let scratch = renderer.get_work_buffer(&isolated, size);
        let expected_size = size.unwrap_or(monitor_size);
        if !scratch.valid()
            || scratch != borrowed.lock()
            || !scratch.is_allocated()
            || scratch.get_mirror_texture().valid()
            || scratch.framebuffer_base().size.get() != expected_size
            || scratch.framebuffer_base().drm_format.get() != format
            || scratch.image_description() != description
        {
            return Err(
                "Scene resources: isolated borrowing did not detach/reuse the scratch framebuffer"
                    .to_string(),
            );
        }
        if mirror.texture_base().size.get() != buffer_size
            || mirror.texture_base().drm_format.get() != buffer_format
        {
            return Err("Scene resources: disposable mirror texture was damaged".to_string());
        }
    }

    owner.set_blur_queued(true);
    // Bookkeeping only: the pixels were never rendered and must not be sampled.
    owner.complete_pre_blur();
    let served = renderer.get_blur_texture(&isolated);
    if owner.blur_dirty()
        || owner.blur_queued()
        || !isolated.read_only_effects()
        || !served.valid()
        || served != owner.blur_framebuffer().get_texture()
        || served == blur.get_texture()
    {
        return Err(
            "Scene resources: completed private cache did not route its own texture".to_string(),
        );
    }
    drop(isolated);
    let after = caller_state(renderer);
    if before.0 != after.0 || before.1 != after.1 || before.2 != after.2 || before.3 != after.3 {
        return Err("Scene resources: the caller's frame state changed".to_string());
    }
    Ok(())
}

/// The workspace background probe, run at the start of a frame of `monitor`:
/// the workspace scene of an idle monitor (no mapped window, no layer
/// surface) is rendered into a pass of its own, without or with the active
/// workspace. The stages are the wallpaper stage (unless the experimental
/// render mode skips the wallpaper of a workspace scene) and, with the
/// workspace, the pre and post windows stages; before the wallpaper stage
/// exactly one element, a clear, is queued; the whole scene queues no other
/// element.
fn probe_workspace_background(monitor: &MonitorSp, with_workspace: bool) -> Reply {
    let workspace = monitor.active_workspace.get();
    if !workspace.valid()
        || window_state().windows().iter().any(|w| w.mapped())
        || !layer_state().layers().is_empty()
    {
        return Err(
            "Background probe requires an active workspace and no mapped clients or layers"
                .to_string(),
        );
    }
    probe_scene_resources(monitor)?;

    let renderer = G_RENDERER
        .try_pin()
        .ok_or_else(|| "The renderer does not exist".to_string())?;
    let ctx = &renderer.context;
    let pass: Up<RenderPass> = make_unique(RenderPass::default());
    let guard = Renderer::redirect_pass(ctx, pass.downgrade());
    BACKGROUND_RUN.with(|run| {
        *run.borrow_mut() = Some(BackgroundRun {
            pass: pass.downgrade(),
            stages: Vec::new(),
            background_before_event: true,
        })
    });
    renderer.render_all_clients_for_workspace(
        ctx,
        monitor,
        &if with_workspace {
            workspace
        } else {
            WorkspaceSp::null()
        },
        &steady_now(),
        &Vector2D::default(),
        1.0,
    );
    let run = BACKGROUND_RUN.with(|run| run.borrow_mut().take());
    drop(guard);
    let run = run.ok_or_else(|| "Background probe lost its state".to_string())?;

    let wallpaper = !with_workspace || ConfigValue::<Integer>::new("render:xp_mode").get() == 0;
    let mut expected = Vec::new();
    if wallpaper {
        expected.push(RenderStage::PostWallpaper);
    }
    if with_workspace {
        expected.push(RenderStage::PreWindows);
        expected.push(RenderStage::PostWindows);
    }
    // Whatever the scene queued must be the background clear and nothing
    // else: with the wallpaper there is one element and it is a clear,
    // without it none.
    let queued_one = pass.single();
    pass.remove_all_of_type("ClearPassElement");
    let clears = usize::from(queued_one && pass.empty());
    if run.stages != expected
        || !run.background_before_event
        || clears != usize::from(wallpaper)
        || (!wallpaper && !pass.empty())
    {
        return Err(format!(
            "Background probe: expected [{}], got [{}], clears {clears}, background before event {}",
            describe(&expected),
            describe(&run.stages),
            run.background_before_event
        ));
    }
    ok()
}

/// `arm_monitor_render_recording <monitor> [workspace probe]`: records the
/// render stages of the next complete frame of that enabled monitor (mirrors
/// included); the output is damaged so a frame follows. With the second
/// argument it runs the workspace background probe at the start of that frame
/// (with the active workspace when true) and `check_monitor_render_recording`
/// reports its verdict.
pub fn arm_monitor_render_recording(args: &Args) -> Reply {
    require_render()?;
    let name = args.str(0)?;
    let background = args.opt_bool(1)?;
    RECORDING.with(|r| *r.borrow_mut() = None);
    let monitor = monitor_state()
        .query()
        .name(name)
        .include_disabled(true)
        .run();
    if !monitor.valid() || !monitor.enabled.get() {
        return Err(format!("No enabled monitor named '{name}'"));
    }
    let target = monitor.downgrade();
    let listener = bus().events.render.stage.listen(on_stage);
    RECORDING.with(|r| {
        *r.borrow_mut() = Some(Recording {
            monitor: target,
            stages: Vec::new(),
            complete: false,
            background,
            result: None,
            _listener: listener,
        })
    });
    // The renderer's damage helper ignores mirrors: the output itself is
    // damaged, so even an already scheduled frame takes the damaged branch.
    let size = monitor.transformed_size.get();
    monitor.add_damage_box(&CBox::new(0.0, 0.0, size.x, size.y));
    monitor.schedule_frame();
    ok()
}

/// `check_monitor_render_recording <mirror>`: the recorded frame had exactly
/// the stages of a frame of an empty workspace (PRE, BEGIN, POST_WALLPAPER,
/// PRE_WINDOWS, POST_WINDOWS, LAST_MOMENT, POST) or of a mirror (PRE, BEGIN,
/// POST_MIRROR, LAST_MOMENT, POST).
pub fn check_monitor_render_recording(args: &Args) -> Reply {
    require_render()?;
    let mirror = args.bool(0)?;
    RECORDING.with(|r| {
        let r = r.borrow();
        let Some(rec) = r.as_ref() else {
            return Err("Monitor render recorder is not armed".to_string());
        };
        if rec.monitor.expired() {
            return Err("Recorded monitor disappeared".to_string());
        }
        if !rec.complete || (rec.background.is_some() && rec.result.is_none()) {
            return Err(format!(
                "Monitor render pending: [{}]",
                describe(&rec.stages)
            ));
        }
        if rec.background.is_some() {
            return rec.result.clone().unwrap_or_else(ok);
        }
        use RenderStage as S;
        let expected: &[RenderStage] = if mirror {
            &[S::Pre, S::Begin, S::PostMirror, S::LastMoment, S::Post]
        } else {
            &[
                S::Pre,
                S::Begin,
                S::PostWallpaper,
                S::PreWindows,
                S::PostWindows,
                S::LastMoment,
                S::Post,
            ]
        };
        if rec.stages != expected {
            return Err(format!(
                "Expected {} frame [{}], recorded [{}]",
                if mirror { "mirror" } else { "normal" },
                describe(expected),
                describe(&rec.stages)
            ));
        }
        ok()
    })
}

/// `reset_monitor_render_recording`: drops the recorder.
pub fn reset_monitor_render_recording(_args: &Args) -> Reply {
    require_render()?;
    RECORDING.with(|r| *r.borrow_mut() = None);
    ok()
}
