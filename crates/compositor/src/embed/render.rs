// HyperWM: the embedded shell's drawing in the
// render pass (hyperwm-embed's `render` and `scene` modules; it takes the
// place of render-stage plugin hooks). The frame clock follows the
// presentation-time protocol (a frame's feedback is sent when the output
// presents it, or discarded).
//
// Owner (fleet Picture and tools): unit embed-render; docs/PICTURE.md section
// "The embedded shell's drawing". render-core calls the hooks at the points
// the module docs of hyperwm-embed's `scene` give (the order of layers).
//
// - `begin_output_frame` calls `Shell::render` for every frame of an output
//   (when the shell draws a scene), takes its images (imported through
//   `texture_from_external_image`) and its scene, and damages what changed;
// - `add_shell_layer` adds the elements of one layer as pass elements, by
//   ascending `z` and commit order; while the shell holds the session lock
//   only its lock-screen elements, while a client holds it none;
// - `end_output_frame` follows the frame to its presentation
//   (`Event::Presented`) and releases the images no element shows any more
//   or that a newer image of the same id replaced (`Event::ImageReleased`,
//   once the GPU has finished every submission made before);
// - the compositor's notifications reach the shell (`Event::Notification`).
//
// The release rule is that of hyperwm-embed's `render` documentation (and of
// HyperTK's fake host): at the end of a frame an image id is released when a
// `ShellImage` with that id replaced an earlier one, or when no element of
// any output refers to it any more. Images of a shell object that goes are
// dropped without events, after the GPU finished with them.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::mem::ManuallyDrop;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::output::output::{
    OUTPUT_PRESENT_HW_CLOCK, OUTPUT_PRESENT_HW_COMPLETION, OUTPUT_PRESENT_VSYNC,
    OUTPUT_PRESENT_ZEROCOPY, PresentEvent, ScheduleFrameReason,
};
use hyperwm_embed::color::ColorDescription;
use hyperwm_embed::geometry::Rect;
use hyperwm_embed::notification::{CompositorNotification, NotificationIcon};
use hyperwm_embed::render::{
    FrameContext, ImageSync, Presentation, RenderOutcome, ShellImage, VulkanDevice,
};
use hyperwm_embed::scene::{Element, ElementRole, SceneCommit, SceneLayer};
use hyperwm_embed::{Event, ImageId, OutputId};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_vulkan::vk;

use crate::desktop::desktop_types::MonitorSp;
use crate::embed::model::{find_monitor, output_id, output_info};
use crate::embed::registration::G_EMBED_MANAGER;
use crate::embed::{events, input, isolation};
use crate::helpers::cm::color_management::PImageDescription;
use crate::helpers::time::time::steady_now;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::notification::notification::Notification;
use crate::output::monitor::Monitor;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::{G_RENDERER, Renderer};
use crate::render::texture::ITexture;
use crate::render::vk::vk_texture::{
    ExternalImage, ExternalImageSync, texture_from_external_image,
};
use crate::render::vulkan::G_VULKAN;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

// --------------------------------------------------------------------- //
// State

/// An image of the shell and its texture on the shared device.
struct ImageEntry {
    image: ShellImage,
    /// Null when the import failed or no renderer runs (the image is then
    /// tracked, but not drawn).
    texture: Sp<dyn ITexture>,
}

/// The frame clock of one output.
#[derive(Default)]
struct OutputFrames {
    monitor: Wp<Monitor>,
    /// The last `FrameContext::sequence` handed out.
    sequence: u64,
    /// The frame the shell was called for and that is being composited.
    in_progress: Option<u64>,
    /// Frames committed to the output, waiting for their presentation.
    committed: VecDeque<u64>,
    /// When the output last presented a frame.
    last_presentation: Option<Duration>,
    /// Between `begin_output_frame` and `end_output_frame`.
    in_frame: bool,
    /// The layers added during the current frame (each once).
    added_layers: BTreeSet<SceneLayer>,
    /// The output's commit and present listeners.
    listeners: Vec<ListenerHandle>,
}

/// Images on their way out: released once `fence` signals, which it does
/// when every submission made before it on the shared queue has completed.
struct ReleaseBatch {
    fence: vk::Fence,
    images: Vec<ImageId>,
}

#[derive(Default)]
struct RenderState {
    images: BTreeMap<ImageId, ImageEntry>,
    /// Ids whose earlier image a newer one replaced in this frame.
    replaced: BTreeSet<ImageId>,
    in_flight: Vec<ReleaseBatch>,
    outputs: BTreeMap<i64, OutputFrames>,
    /// The outputs the shell asked a frame of (`RenderOutcome::needs_frame`,
    /// `Host::schedule_frame`) that it was not called for yet. A request
    /// made during a frame outlives that frame's commit, which clears the
    /// backend's needs-frame flag (docs/PICTURE.md section 4.8).
    frames_wanted: BTreeMap<i64, Wp<Monitor>>,
    /// Counts the shell objects that went (a render outcome of a shell that
    /// went during its call is stale).
    generation: u64,
    /// The notifications already handed to the shell.
    notified: Vec<Wp<Notification>>,
    /// Polls the release fences while batches are in flight.
    release_timer: Sp<EventLoopTimer>,
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md
    // section 5); the shell's images go in `drop_shell_render`.
    static STATE: ManuallyDrop<RefCell<RenderState>> = ManuallyDrop::new(RefCell::new(RenderState::default()));
}

fn with_state<R>(f: impl FnOnce(&mut RenderState) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

// --------------------------------------------------------------------- //
// The device

/// `Host::vulkan_device`: the renderer's device and queue, once the renderer
/// runs.
pub fn vulkan_device() -> Option<VulkanDevice> {
    let vkimpl = G_VULKAN.try_pin()?;
    let context = vkimpl.vulkan_context()?;
    drop(vkimpl);
    let ext = context.external_device();
    let mut device = VulkanDevice::new(
        ext.get_instance_proc_addr,
        ext.instance,
        ext.physical_device,
        ext.device,
        ext.queue_family_index,
        ext.queue_index,
        ext.queue,
    );
    device.api_version = ext.api_version;
    device.instance_extensions = ext.instance_extensions;
    device.device_extensions = ext.device_extensions;
    // hyperwm-vulkan enables timeline semaphores on every device it creates.
    device.timeline_semaphores = true;
    device.drm_render_node = context.info().render_node.map(|n| (n.major(), n.minor()));
    Some(device)
}

// --------------------------------------------------------------------- //
// Frames

/// Whether the registered shell draws a scene (`ShellFeatures::scene`).
fn shell_draws_scene() -> bool {
    G_EMBED_MANAGER.try_pin().is_some_and(|mgr| {
        mgr.active()
            && mgr
                .registration
                .borrow()
                .as_ref()
                .is_some_and(|r| r.features.scene)
    })
}

/// Whether nothing of the shell is drawn or offered on `monitor` (a kiosk
/// output, docs/KIOSK.md).
pub(crate) fn hidden_output(monitor: &MonitorSp) -> bool {
    crate::kiosk::kiosk_manager::is_kiosk_output(monitor)
}

/// `Host::schedule_frame`: a frame of the output, for which the shell is
/// called before the compositor's next render pass.
pub fn schedule_frame(output: OutputId) -> Result<(), hyperwm_embed::HostError> {
    let monitor = find_monitor(output);
    if !monitor.valid() || hidden_output(&monitor) {
        return Err(hyperwm_embed::HostError::NoSuchOutput(output));
    }
    want_frame(&monitor);
    Ok(())
}

/// The shell wants a frame of `monitor`: the request is kept until the
/// shell's render for that output is called, and a frame is scheduled so
/// that an idle output gets a frame event.
fn want_frame(monitor: &MonitorSp) {
    with_state(|s| {
        s.frames_wanted
            .insert(monitor.id.get(), monitor.downgrade());
    });
    // Scheduling a frame sets the output's needs-frame flag and asks the
    // backend for a frame event. The flag alone does not survive a request
    // made during a frame: that frame's commit clears it.
    monitor.schedule_frame_reason(ScheduleFrameReason::Animation);
}

/// Whether the shell asked a frame of `monitor` that it was not called for
/// yet. The renderer lets such a frame through although nothing else needs
/// it (no damage, no needs-frame flag of the output).
pub fn shell_wants_frame(monitor: &MonitorSp) -> bool {
    if !monitor.valid() {
        return false;
    }
    let id = monitor.id.get();
    let weak = monitor.downgrade();
    with_state(|s| s.frames_wanted.get(&id).is_some_and(|w| *w == weak))
}

/// The output's refresh interval (zero when unknown).
fn refresh_interval(monitor: &MonitorSp) -> Duration {
    let rate = f64::from(monitor.refresh_rate.get());
    if rate.is_finite() && rate > 0.0 {
        Duration::from_secs_f64(1.0 / rate)
    } else {
        Duration::ZERO
    }
}

/// When the next frame of the output turns into light: the next vblank after
/// now on the grid of its last presentation, else one refresh from now.
fn predicted_presentation(last: Option<Duration>, refresh: Duration, now: Duration) -> Duration {
    match last {
        Some(last) if !refresh.is_zero() && last <= now => {
            let elapsed = now - last;
            let periods = elapsed.as_nanos() / refresh.as_nanos() + 1;
            last + Duration::from_nanos((refresh.as_nanos() * periods) as u64)
        }
        _ => now + refresh,
    }
}

/// Installs the listeners that follow `monitor`'s frames to their
/// presentation (once per monitor).
fn ensure_output(monitor: &MonitorSp) {
    let id = monitor.id.get();
    let fresh = with_state(|s| {
        let entry = s.outputs.entry(id).or_default();
        if entry.monitor.valid() && entry.monitor == monitor.downgrade() {
            return false;
        }
        // A new monitor under a known id: start over.
        let old = std::mem::take(entry);
        drop(old);
        entry.monitor = monitor.downgrade();
        true
    });
    if !fresh {
        return;
    }
    let mut listeners = Vec::new();
    let weak = monitor.downgrade();
    listeners.push(monitor.events.commit.listen(move |_| {
        if let Some(m) = weak.try_pin() {
            on_output_commit(m.id.get());
        }
    }));
    let output = monitor.output.get();
    if output.valid() {
        let weak = monitor.downgrade();
        listeners.push(
            output
                .output_base()
                .events
                .present
                .listen(move |event: &PresentEvent| {
                    if let Some(m) = weak.try_pin() {
                        on_output_present(m.id.get(), event);
                    }
                }),
        );
    }
    with_state(|s| {
        if let Some(entry) = s.outputs.get_mut(&id) {
            entry.listeners = listeners;
        }
    });
}

/// The output committed: the frame being composited goes to the output.
fn on_output_commit(id: i64) {
    with_state(|s| {
        if let Some(o) = s.outputs.get_mut(&id)
            && let Some(seq) = o.in_progress.take()
        {
            o.committed.push_back(seq);
        }
    });
}

/// The output presented (or discarded) a commit: the oldest frame waiting
/// for it gets its presentation.
fn on_output_present(id: i64, event: &PresentEvent) {
    let now = steady_now();
    let time = match event.when {
        // As the monitor's present listener: a timestamp of the first seconds
        // of the clock is not valid.
        Some(when) if when.tv_sec > 2 => Duration::new(when.tv_sec as u64, when.tv_nsec as u32),
        _ => now,
    };
    let reported = with_state(|s| {
        let o = s.outputs.get_mut(&id)?;
        if event.presented {
            o.last_presentation = Some(time);
        }
        let seq = o.committed.pop_front()?;
        let monitor = o.monitor.lock();
        if !monitor.valid() {
            return None;
        }
        let mut p = Presentation::default();
        p.output = output_id(&monitor);
        p.sequence = seq;
        p.discarded = !event.presented;
        if event.presented {
            let hw_clock = event.when.is_some_and(|w| w.tv_sec > 2)
                && (event.flags & OUTPUT_PRESENT_HW_CLOCK) != 0;
            p.time = time;
            p.refresh = if event.refresh > 0 {
                Duration::from_nanos(event.refresh as u64)
            } else {
                refresh_interval(&monitor)
            };
            p.vsync = (event.flags & OUTPUT_PRESENT_VSYNC) != 0;
            p.hw_clock = hw_clock;
            p.hw_completion = (event.flags & OUTPUT_PRESENT_HW_COMPLETION) != 0;
            p.zero_copy = (event.flags & OUTPUT_PRESENT_ZEROCOPY) != 0;
        }
        Some(p)
    });
    if let Some(p) = reported {
        events::forward(Event::Presented(p));
    }
}

/// A frame the shell was called for that never reaches the output.
fn discarded(output: OutputId, sequence: u64) -> Event {
    let mut p = Presentation::default();
    p.output = output;
    p.sequence = sequence;
    p.discarded = true;
    Event::Presented(p)
}

/// Asks the shell for the output's frame (`Shell::render` with a
/// `FrameContext`) before the pass is built, takes its new images and scene,
/// and damages what they change. Returns whether the whole output needs
/// damage (it does not: the damage of the changed elements is added here).
pub fn begin_output_frame(ctx: &RenderContext, monitor: &MonitorSp) -> bool {
    let _ = ctx;
    if !monitor.valid() {
        return false;
    }
    // The shell's render for this output is called now (or never, for a
    // hidden output or a shell without a scene): its earlier request is
    // answered. A request made during the render (or after it) asks for the
    // next frame; one made by the events delivered before the render is
    // answered by it (cleared again right before the call).
    with_state(|s| {
        s.frames_wanted.remove(&monitor.id.get());
    });
    poll_releases();
    prune_outputs();
    forward_new_notifications();
    if hidden_output(monitor) {
        return false;
    }
    ensure_output(monitor);
    let id = monitor.id.get();
    with_state(|s| {
        if let Some(o) = s.outputs.get_mut(&id) {
            o.in_frame = true;
            o.added_layers.clear();
        }
    });
    if !shell_draws_scene() {
        return false;
    }

    let info = output_info(monitor);
    let now = steady_now();
    let refresh = refresh_interval(monitor);
    let (frame, generation) = with_state(|s| {
        let o = s.outputs.get_mut(&id).expect("ensured above");
        o.sequence += 1;
        // A frame that was called for but never committed is discarded.
        let stale = o.in_progress.replace(o.sequence);
        let mut frame = FrameContext::default();
        frame.output = output_id(monitor);
        frame.sequence = o.sequence;
        frame.predicted_presentation = predicted_presentation(o.last_presentation, refresh, now);
        frame.refresh_interval = refresh;
        let pixel = monitor.pixel_size.get();
        frame.size_px = (
            pixel.x.round().max(0.0) as u32,
            pixel.y.round().max(0.0) as u32,
        );
        frame.scale = f64::from(monitor.scale.get());
        frame.transform = info.transform;
        frame.target_color = info.color;
        ((frame, stale), s.generation)
    });
    let (frame, stale) = frame;
    if let Some(stale) = stale {
        events::forward(discarded(frame.output, stale));
    }

    // The events delivered since the request was cleared above (released
    // images, a discarded frame) may have made the shell ask again; this
    // render answers that request too, so it does not cost an extra frame.
    with_state(|s| {
        s.frames_wanted.remove(&id);
    });
    let outcome = isolation::call_shell(|shell| shell.render(&frame));
    let current_generation = with_state(|s| s.generation);
    let Some(outcome) = outcome else {
        // The shell panicked (and was restarted without its elements): the
        // output is drawn without them from this frame on.
        with_state(|s| {
            if let Some(o) = s.outputs.get_mut(&id) {
                o.in_progress = None;
            }
        });
        return current_generation != generation;
    };
    if current_generation != generation {
        // A restart during the call dropped the shell that answered; its
        // outcome is stale.
        drop_shell_value(outcome);
        return true;
    }
    apply_outcome(monitor, outcome);
    false
}

/// Takes what `Shell::render` returned.
fn apply_outcome(monitor: &MonitorSp, outcome: RenderOutcome) {
    let RenderOutcome {
        images,
        commit,
        needs_frame,
        ..
    } = outcome;
    apply_images(images);
    if let Some(commit) = commit {
        if commit.output != output_id(monitor) {
            let target = find_monitor(commit.output);
            if target.valid() && !hidden_output(&target) {
                commit_scene(&target, commit);
            } else {
                crate::log!(
                    Err,
                    "embed: the shell's frame commit names an unknown output {}",
                    commit.output.0
                );
            }
        } else {
            commit_scene(monitor, commit);
        }
    }
    if needs_frame {
        want_frame(monitor);
    }
}

/// Replaces the shell's elements on `monitor` (a commit of `Shell::render`
/// or `Host::commit_scene`) and damages what changed.
pub(crate) fn commit_scene(monitor: &MonitorSp, commit: SceneCommit) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let old = mgr
        .scene
        .outputs
        .borrow()
        .get(&commit.output)
        .map(|c| c.elements.clone())
        .unwrap_or_default();
    let new = commit.elements.clone();
    mgr.scene.commit(commit);
    drop(mgr);
    damage_scene_change(monitor, &old, &new);
    input::scene_changed();
}

/// Imports the shell's new and changed images.
fn apply_images(images: Vec<ShellImage>) {
    for image in images {
        let texture = import_image(&image);
        let id = image.id;
        let old = with_state(|s| {
            let old = s.images.insert(
                id,
                ImageEntry {
                    image: image.clone(),
                    texture,
                },
            );
            if old.is_some() {
                s.replaced.insert(id);
            }
            old
        });
        drop(old);
        damage_image(&image);
    }
}

/// The image as a texture of the renderer (null without a renderer or when
/// the device cannot sample it).
fn import_image(image: &ShellImage) -> Sp<dyn ITexture> {
    let external = ExternalImage {
        image: image.image,
        format: image.format,
        width: image.width,
        height: image.height,
        layout: image.layout,
        premultiplied: image.premultiplied,
        sync: match image.sync {
            ImageSync::Timeline { semaphore, value } => {
                ExternalImageSync::Timeline { semaphore, value }
            }
            _ => ExternalImageSync::QueueOrder,
        },
    };
    let texture = texture_from_external_image(&external);
    if texture.valid() {
        if let Some(desc) = image_description(&image.color) {
            texture.texture_base().image_description.set(desc);
        }
    } else if G_VULKAN.valid() {
        crate::log!(
            Err,
            "embed: the shell's image {} ({:?}, {}x{}) cannot be sampled",
            image.id.0,
            image.format,
            image.width,
            image.height
        );
    }
    texture
}

/// The renderer's image description of a colour description; `None` for
/// sRGB, which is the renderer's default.
fn image_description(color: &ColorDescription) -> Option<PImageDescription> {
    use crate::helpers::cm::color_management::{
        ImageDescription, ImageDescriptionData, Primaries as P, TransferFunction as T,
    };
    use hyperwm_embed::color::{Primaries, TransferFunction};

    if *color == ColorDescription::srgb() {
        return None;
    }
    let mut data = ImageDescriptionData::default();
    let chroma = |c: &hyperwm_embed::color::Chromaticities| {
        let xy = |v: (f64, f64)| hyperwm_graphics::color::Xy { x: v.0, y: v.1 };
        hyperwm_graphics::color::PcPrimaries {
            red: xy(c.red),
            green: xy(c.green),
            blue: xy(c.blue),
            white: xy(c.white),
        }
    };
    let named = match color.primaries {
        Primaries::Srgb => Some(P::Srgb),
        Primaries::PalM => Some(P::PalM),
        Primaries::Pal => Some(P::Pal),
        Primaries::Ntsc => Some(P::Ntsc),
        Primaries::GenericFilm => Some(P::GenericFilm),
        Primaries::Bt2020 => Some(P::Bt2020),
        Primaries::CieXyz => Some(P::Cie1931Xyz),
        Primaries::DciP3 => Some(P::DciP3),
        Primaries::DisplayP3 => Some(P::DisplayP3),
        Primaries::AdobeRgb => Some(P::AdobeRgb),
        Primaries::Custom(c) => {
            data.primaries = chroma(&c);
            None
        }
        _ => Some(P::Srgb),
    };
    if let Some(named) = named {
        data.primaries_name_set = true;
        data.primaries_named = named;
        data.primaries = *crate::helpers::cm::color_management::get_primaries(named);
    }
    data.transfer_function = match color.transfer {
        TransferFunction::Srgb => T::Srgb,
        TransferFunction::Bt1886 => T::Bt1886,
        TransferFunction::Gamma22 => T::Gamma22,
        TransferFunction::Gamma28 => T::Gamma28,
        TransferFunction::St240 => T::St240,
        TransferFunction::ExtLinear => T::ExtLinear,
        TransferFunction::Log100 => T::Log100,
        TransferFunction::Log316 => T::Log316,
        TransferFunction::Xvycc => T::Xvycc,
        TransferFunction::ExtSrgb => T::ExtSrgb,
        TransferFunction::St2084Pq => T::St2084Pq,
        TransferFunction::St428 => T::St428,
        TransferFunction::Hlg => T::Hlg,
        _ => T::Srgb,
    };
    data.luminances.min = color.luminances.min as f32;
    data.luminances.max = color.luminances.max as u32;
    data.luminances.reference = color.luminances.reference as u32;
    if let Some(m) = &color.mastering {
        data.mastering_primaries = chroma(&m.primaries);
        data.mastering_luminances.min = m.min_luminance as f32;
        data.mastering_luminances.max = m.max_luminance as u32;
    }
    data.max_cll = color.max_cll.map_or(0, |v| v as u32);
    data.max_fall = color.max_fall.map_or(0, |v| v as u32);
    Some(ImageDescription::from_data(&data))
}

/// After the frame was submitted: the frame goes on to its presentation
/// (or is discarded when nothing was committed), and the images no element
/// shows any more or that were replaced go out (`Event::ImageReleased` once
/// the GPU finished with them).
pub fn end_output_frame(ctx: &RenderContext, monitor: &MonitorSp) {
    let _ = ctx;
    if !monitor.valid() {
        return;
    }
    let id = monitor.id.get();
    let async_commit = monitor.commit_coordinator.has_pending_commit();
    let dropped = with_state(|s| {
        let o = s.outputs.get_mut(&id)?;
        o.in_frame = false;
        o.added_layers.clear();
        let seq = o.in_progress.take()?;
        if async_commit {
            // The commit is queued; its commit and present events follow.
            o.committed.push_back(seq);
            None
        } else {
            Some(seq)
        }
    });
    if let Some(seq) = dropped {
        events::forward(discarded(output_id(monitor), seq));
    }
    retire_images();
    poll_releases();
}

// --------------------------------------------------------------------- //
// Images on their way out

/// The end-of-frame release rule: replaced images, and images no element of
/// any output refers to.
fn retire_images() {
    let referenced: BTreeSet<ImageId> = G_EMBED_MANAGER
        .try_pin()
        .map(|mgr| {
            mgr.scene
                .outputs
                .borrow()
                .values()
                .flat_map(|c| c.elements.iter().filter_map(|e| e.image))
                .collect()
        })
        .unwrap_or_default();
    let (released, textures) = with_state(|s| {
        let mut released: BTreeSet<ImageId> = std::mem::take(&mut s.replaced);
        let unreferenced: Vec<ImageId> = s
            .images
            .keys()
            .filter(|id| !referenced.contains(id))
            .copied()
            .collect();
        let mut textures = Vec::new();
        for id in unreferenced {
            if let Some(entry) = s.images.remove(&id) {
                textures.push(entry.texture);
            }
            released.insert(id);
        }
        (released, textures)
    });
    // The textures go first (the renderer keeps what a submission still
    // reads until it has completed).
    drop(textures);
    if released.is_empty() {
        return;
    }
    release_after_gpu(released.into_iter().collect());
}

/// Releases `images` once every submission on the shared queue so far has
/// completed: an empty submission with a fence (vkQueueSubmit2's fence
/// signal covers every command earlier in submission order).
fn release_after_gpu(images: Vec<ImageId>) {
    let Some(vkimpl) = G_VULKAN.try_pin() else {
        // Nothing reads them without a renderer.
        for id in images {
            events::forward(Event::ImageReleased(id));
        }
        return;
    };
    // Whatever the renderer recorded so far goes to the queue first.
    vkimpl.flush(None, None);
    let context = vkimpl.context();
    drop(vkimpl);
    let device = context.device();
    // SAFETY: valid creation info on the renderer's device.
    let fence = match unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) } {
        Ok(fence) => fence,
        Err(e) => {
            crate::log!(
                Err,
                "embed: vkCreateFence failed ({:?}); waiting for the queue instead",
                e
            );
            if let Err(e) = context.graphics_queue().wait_idle() {
                crate::log!(Err, "embed: vkQueueWaitIdle failed: {}", e);
            }
            for id in images {
                events::forward(Event::ImageReleased(id));
            }
            return;
        }
    };
    if let Err(e) = context.graphics_queue().submit(&[], fence) {
        crate::log!(
            Err,
            "embed: the release fence could not be submitted ({}); waiting for the queue",
            e
        );
        if let Err(e) = context.graphics_queue().wait_idle() {
            crate::log!(Err, "embed: vkQueueWaitIdle failed: {}", e);
        }
        // SAFETY: the fence was never submitted.
        unsafe { device.destroy_fence(fence, None) };
        for id in images {
            events::forward(Event::ImageReleased(id));
        }
        return;
    }
    with_state(|s| s.in_flight.push(ReleaseBatch { fence, images }));
    arm_release_timer();
}

/// Polls the fences of the batches in flight while there are any.
fn arm_release_timer() {
    let Some(manager) = G_EVENT_LOOP_MANAGER.try_pin() else {
        return;
    };
    let timer = with_state(|s| {
        if !s.release_timer.valid() {
            s.release_timer = make_shared(EventLoopTimer::new(
                None,
                Rc::new(|_timer: Sp<EventLoopTimer>| {
                    poll_releases();
                    if with_state(|s| !s.in_flight.is_empty()) {
                        arm_release_timer();
                    }
                }),
            ));
        }
        s.release_timer.clone()
    });
    manager.add_timer(timer.clone());
    drop(manager);
    timer.update_timeout(Some(Duration::from_millis(1)));
}

/// Sends `Event::ImageReleased` for every batch whose fence has signalled.
pub fn poll_releases() {
    let pending = with_state(|s| !s.in_flight.is_empty());
    if !pending {
        return;
    }
    let Some(vkimpl) = G_VULKAN.try_pin() else {
        return;
    };
    let context = vkimpl.context();
    drop(vkimpl);
    let device = context.device();
    let done: Vec<ReleaseBatch> = with_state(|s| {
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut s.in_flight)
            .into_iter()
            // SAFETY: the fence belongs to the renderer's device.
            .partition(|b| unsafe { device.get_fence_status(b.fence) }.unwrap_or(true));
        s.in_flight = waiting;
        done
    });
    for batch in done {
        // SAFETY: the fence has signalled; nothing waits on it.
        unsafe { device.destroy_fence(batch.fence, None) };
        for id in batch.images {
            events::forward(Event::ImageReleased(id));
        }
    }
}

/// The images the compositor holds of the shell (tests, diagnostics).
pub fn shell_image_ids() -> Vec<ImageId> {
    with_state(|s| s.images.keys().copied().collect())
}

/// How many release batches wait for the GPU (tests).
pub fn releases_in_flight() -> usize {
    with_state(|s| s.in_flight.len())
}

// --------------------------------------------------------------------- //
// The elements in the render pass

/// Whether the shell draws the output's wallpaper (a visible element with
/// `ElementRole::Wallpaper` on the Desktop layer whose image it handed
/// over), so the renderer leaves out its own background.
pub fn shell_draws_wallpaper(monitor: &MonitorSp) -> bool {
    if !monitor.valid() || hidden_output(monitor) {
        return false;
    }
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return false;
    };
    let outputs = mgr.scene.outputs.borrow();
    let Some(commit) = outputs.get(&output_id(monitor)) else {
        return false;
    };
    commit.elements.iter().any(|e| {
        e.visible
            && e.layer == SceneLayer::Desktop
            && e.role == ElementRole::Wallpaper
            && e.opacity > 0.0
            && e.image.is_some_and(|id| {
                with_state(|s| s.images.get(&id).is_some_and(|i| i.texture.valid()))
            })
    })
}

/// Which of the shell's elements are drawn now: all of them, only the lock
/// screen's while the shell holds the session lock, none while a client
/// holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LockFilter {
    All,
    LockScreen,
    Nothing,
}

fn lock_filter() -> LockFilter {
    if input::client_holds_lock() {
        LockFilter::Nothing
    } else if input::session_locked() {
        LockFilter::LockScreen
    } else {
        LockFilter::All
    }
}

/// The elements of `layer` on `monitor` that are drawn, back to front
/// (ascending `z`, then commit order).
pub fn drawn_elements(monitor: &MonitorSp, layer: SceneLayer) -> Vec<Element> {
    let filter = lock_filter();
    if filter == LockFilter::Nothing || !monitor.valid() || hidden_output(monitor) {
        return Vec::new();
    }
    // While the overview shows, only the wallpaper stays of the Desktop
    // layer (docs/OVERVIEW.md section 13.1 item 1).
    let wallpaper_only = layer == SceneLayer::Desktop
        && filter == LockFilter::All
        && crate::overview::render::background_policy(monitor).is_some();
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return Vec::new();
    };
    let outputs = mgr.scene.outputs.borrow();
    let Some(commit) = outputs.get(&output_id(monitor)) else {
        return Vec::new();
    };
    let mut elements: Vec<(usize, Element)> = commit
        .elements
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            e.layer == layer
                && e.visible
                && e.image.is_some()
                && e.opacity > 0.0
                && e.role != ElementRole::OverviewBackground
                && (filter == LockFilter::All || e.lock_screen)
                && (!wallpaper_only || e.role == ElementRole::Wallpaper)
        })
        .map(|(i, e)| (i, e.clone()))
        .collect();
    elements.sort_by_key(|(i, e)| (e.z, *i));
    elements.into_iter().map(|(_, e)| e).collect()
}

/// Adds the shell's elements of `layer` on `monitor` to the context's pass
/// (pass elements drawing the shell's images on the shared device). While
/// the session is locked only the lock-screen elements are drawn. Within one
/// frame of the output each layer is added once.
pub fn add_shell_layer(ctx: &RenderContext, monitor: &MonitorSp, layer: SceneLayer) {
    if !monitor.valid() {
        return;
    }
    let id = monitor.id.get();
    let again = with_state(|s| {
        s.outputs
            .get_mut(&id)
            .is_some_and(|o| o.in_frame && !o.added_layers.insert(layer))
    });
    if again {
        return;
    }
    for element in shell_pass_elements(monitor, layer) {
        Renderer::add_pass_element(ctx, element);
    }
}

/// The pass elements of the drawn elements of `layer` on `monitor`.
pub fn shell_pass_elements(monitor: &MonitorSp, layer: SceneLayer) -> Vec<Up<dyn IPassElement>> {
    let scale = f64::from(monitor.scale.get());
    drawn_elements(monitor, layer)
        .iter()
        .filter_map(|e| {
            let id = e.image?;
            let entry = with_state(|s| {
                s.images
                    .get(&id)
                    .map(|i| (i.texture.clone(), i.image.width, i.image.height))
            });
            let (texture, width, height) = entry?;
            if !texture.valid() {
                return None;
            }
            ShellElementPass::new(e, texture, width, height, scale)
                .map(|p| upcast!(make_unique(p), dyn IPassElement))
        })
        .collect()
}

/// `floor(v * scale + 0.5)`: logical to pixels, per edge.
fn to_px(v: f64, scale: f64) -> f64 {
    (v * scale + 0.5).floor()
}

/// A logical rectangle (output-local) as the pixel box its edges round to.
pub(crate) fn pixel_box(rect: &Rect, scale: f64) -> CBox {
    let x0 = to_px(rect.x, scale);
    let y0 = to_px(rect.y, scale);
    let x1 = to_px(rect.x + rect.width, scale);
    let y1 = to_px(rect.y + rect.height, scale);
    CBox::new(x0, y0, x1 - x0, y1 - y0)
}

/// One element of the shell in the render pass: a custom element whose
/// sub-elements draw its image (a texture element, between the scopes that
/// set and reset the source rectangle's texture coordinates).
pub struct ShellElementPass {
    base: PassElementBase,
    /// The texture element's data (box and clip in monitor pixels).
    pub data: TexRenderData,
    /// The source rectangle as texture coordinates (top left, bottom right).
    pub uv: Option<(Vector2D, Vector2D)>,
}

impl ShellElementPass {
    /// The pass element of `element` showing `texture` (`width` x `height`
    /// pixels) on an output of `scale`; `None` when nothing of it is
    /// visible.
    pub fn new(
        element: &Element,
        texture: Sp<dyn ITexture>,
        width: u32,
        height: u32,
        scale: f64,
    ) -> Option<ShellElementPass> {
        if width == 0 || height == 0 {
            return None;
        }
        let box_ = pixel_box(&element.rect, scale);
        if box_.empty() {
            return None;
        }
        let clip_box = match &element.clip {
            Some(clip) => {
                let clip = pixel_box(clip, scale).intersection(&box_);
                if clip.empty() {
                    return None;
                }
                clip
            }
            None => CBox::default(),
        };
        let uv = element.source.and_then(|src| {
            if src.width <= 0 || src.height <= 0 {
                return None;
            }
            let (w, h) = (f64::from(width), f64::from(height));
            let tl = Vector2D::new(f64::from(src.x) / w, f64::from(src.y) / h);
            let br = Vector2D::new(
                f64::from(src.x + src.width) / w,
                f64::from(src.y + src.height) / h,
            );
            (tl != Vector2D::new(0.0, 0.0) || br != Vector2D::new(1.0, 1.0)).then_some((tl, br))
        });
        let data = TexRenderData {
            tex: texture,
            box_,
            a: element.opacity.clamp(0.0, 1.0),
            clip_box,
            blur: element.blur_behind,
            allow_custom_uv: uv.is_some(),
            ..TexRenderData::default()
        };
        Some(ShellElementPass {
            base: PassElementBase::default(),
            data,
            uv,
        })
    }

    /// Whether the element's texture uses live blur (no layer
    /// surface and no window own it).
    fn uses_live_blur(&self, ctx: &RenderContext) -> bool {
        if !self.data.blur {
            return false;
        }
        if let Some(live) = self.data.live_blur_override {
            return live;
        }
        self.data.block_blur_optimization.unwrap_or(false)
            || !G_RENDERER
                .try_pin()
                .is_some_and(|r| r.should_use_new_blur_optimizations(ctx, Sp::null(), Sp::null()))
    }
}

hyperwm_utils::impl_castable!(ShellElementPass: dyn IPassElement);
impl hyperwm_utils::memory::Object for ShellElementPass {}

impl IPassElement for ShellElementPass {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let _ = ctx;
        let texture: Up<dyn IPassElement> = upcast!(
            make_unique(TexPassElement::new(self.data.clone())),
            dyn IPassElement
        );
        // The shell's images may be translucent: they are blended (the state
        // surfaces leave behind); one that is not premultiplied is
        // premultiplied by the surface shader (its texture is marked
        // straight-alpha at import).
        let mut elements: Vec<Up<dyn IPassElement>> = vec![
            upcast!(make_unique(DrawStateScope::new(self.uv)), dyn IPassElement),
            texture,
        ];
        if self.uv.is_some() {
            elements.push(upcast!(
                make_unique(DrawStateScope::new(None)),
                dyn IPassElement
            ));
        }
        elements
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        self.uses_live_blur(ctx)
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        self.data.blur && !self.uses_live_blur(ctx)
    }

    fn bounding_box(&self, ctx: &RenderContext) -> Option<CBox> {
        // As the texture pass element: the box in monitor-local logical coordinates.
        let monitor = ctx.data.borrow().monitor.lock();
        let scale = if monitor.valid() {
            f64::from(monitor.scale.get())
        } else {
            1.0
        };
        let mut b = self.data.box_;
        if !self.data.clip_box.empty() {
            b = b.intersection(&self.data.clip_box);
        }
        Some(*b.copy().scale(1.0 / scale).round())
    }

    fn pass_name(&self) -> &'static str {
        "ShellElementPass"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
}

/// Enables blending and sets (or, with `None`, resets) the texture
/// coordinates of the primary surface in the render data, around a texture
/// element that draws a source rectangle of its image (custom UV).
struct DrawStateScope {
    base: PassElementBase,
    uv: Option<(Vector2D, Vector2D)>,
}

impl DrawStateScope {
    fn new(uv: Option<(Vector2D, Vector2D)>) -> DrawStateScope {
        DrawStateScope {
            base: PassElementBase::default(),
            uv,
        }
    }
}

hyperwm_utils::impl_castable!(DrawStateScope: dyn IPassElement);
impl hyperwm_utils::memory::Object for DrawStateScope {}

impl IPassElement for DrawStateScope {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.blend(true);
        }
        let (tl, br) = self
            .uv
            .unwrap_or((Vector2D::new(-1.0, -1.0), Vector2D::new(-1.0, -1.0)));
        let mut d = ctx.data.borrow_mut(); // leaf
        d.primary_surface_uv_top_left = tl;
        d.primary_surface_uv_bottom_right = br;
        Vec::new()
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        false
    }

    fn undiscardable(&self, ctx: &RenderContext) -> bool {
        let _ = ctx;
        true
    }

    fn pass_name(&self) -> &'static str {
        "DrawStateScope"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
}

// --------------------------------------------------------------------- //
// Damage

/// Damages an output-local logical rectangle of `monitor` (one pixel wider
/// on each side, for linear filtering).
fn damage_rect(monitor: &MonitorSp, rect: &Rect) {
    let scale = f64::from(monitor.scale.get());
    let mut b = pixel_box(rect, scale);
    if b.empty() {
        return;
    }
    b.expand(1.0);
    monitor.add_damage_box(&b);
}

/// Whether an element shows anything (drawing-wise).
fn element_drawn(e: &Element) -> bool {
    e.visible && e.image.is_some() && e.opacity > 0.0 && e.role != ElementRole::OverviewBackground
}

/// The rectangle an element draws into (its rect, clipped).
fn element_extent(e: &Element) -> Option<Rect> {
    let r = e.rect;
    match &e.clip {
        None => Some(r),
        Some(c) => {
            let x0 = r.x.max(c.x);
            let y0 = r.y.max(c.y);
            let x1 = (r.x + r.width).min(c.x + c.width);
            let y1 = (r.y + r.height).min(c.y + c.height);
            (x1 > x0 && y1 > y0).then_some(Rect {
                x: x0,
                y: y0,
                width: x1 - x0,
                height: y1 - y0,
            })
        }
    }
}

/// Damages what a new element list changes against the old one on
/// `monitor`: the extents of elements that appeared, went, moved or changed
/// (their place in the commit included).
pub(crate) fn damage_scene_change(monitor: &MonitorSp, old: &[Element], new: &[Element]) {
    if !monitor.valid() {
        return;
    }
    let index = |list: &[Element]| -> BTreeMap<hyperwm_embed::ElementId, (usize, Element)> {
        list.iter()
            .enumerate()
            .map(|(i, e)| (e.id, (i, e.clone())))
            .collect()
    };
    let old_map = index(old);
    let new_map = index(new);
    for (id, (i, e)) in &old_map {
        let same = new_map.get(id).is_some_and(|(j, n)| i == j && n == e);
        if !same && element_drawn(e) {
            if let Some(r) = element_extent(e) {
                damage_rect(monitor, &r);
            }
        }
    }
    for (id, (i, e)) in &new_map {
        let same = old_map.get(id).is_some_and(|(j, o)| i == j && o == e);
        if !same && element_drawn(e) {
            if let Some(r) = element_extent(e) {
                damage_rect(monitor, &r);
            }
        }
    }
}

/// Damages the parts of the elements showing `image` that its damage
/// covers (all of them without damage rectangles).
fn damage_image(image: &ShellImage) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let mut targets: Vec<(OutputId, Element)> = Vec::new();
    for (output, commit) in mgr.scene.outputs.borrow().iter() {
        for e in &commit.elements {
            if e.image == Some(image.id) && element_drawn(e) {
                targets.push((*output, e.clone()));
            }
        }
    }
    drop(mgr);
    for (output, e) in targets {
        let monitor = find_monitor(output);
        if !monitor.valid() {
            continue;
        }
        let Some(extent) = element_extent(&e) else {
            continue;
        };
        match &image.damage {
            None => damage_rect(&monitor, &extent),
            Some(rects) => {
                let (sx, sy, sw, sh) = match e.source {
                    Some(s) if s.width > 0 && s.height > 0 => (
                        f64::from(s.x),
                        f64::from(s.y),
                        f64::from(s.width),
                        f64::from(s.height),
                    ),
                    _ => (0.0, 0.0, f64::from(image.width), f64::from(image.height)),
                };
                if sw <= 0.0 || sh <= 0.0 {
                    continue;
                }
                let kx = e.rect.width / sw;
                let ky = e.rect.height / sh;
                for d in rects {
                    let r = Rect {
                        x: e.rect.x + (f64::from(d.x) - sx) * kx,
                        y: e.rect.y + (f64::from(d.y) - sy) * ky,
                        width: f64::from(d.width) * kx,
                        height: f64::from(d.height) * ky,
                    };
                    let mut probe = e.clone();
                    probe.rect = r;
                    probe.clip = Some(extent);
                    if let Some(r) = element_extent(&probe) {
                        damage_rect(&monitor, &r);
                    }
                }
            }
        }
    }
}

/// The session lock changed (or the shell went): what is drawn of the shell
/// changes on every output.
pub(crate) fn lock_changed() {
    let Some(renderer) = G_RENDERER.try_pin() else {
        return;
    };
    for monitor in monitor_state().monitors() {
        renderer.damage_monitor(&monitor);
    }
}

// --------------------------------------------------------------------- //
// Notifications

/// Hands the compositor's notifications the shell has not seen yet to it
/// (`Event::Notification`); the notification overlay calls it when it adds
/// one, and every frame catches what it missed.
pub fn forward_new_notifications() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if !mgr.active() {
        return;
    }
    drop(mgr);
    let overlay = crate::notification::notification_overlay::overlay();
    let Some(overlay) = overlay.try_pin() else {
        return;
    };
    let current = overlay.get_notifications();
    drop(overlay);
    let new: Vec<Sp<Notification>> = with_state(|s| {
        s.notified.retain(|n| n.valid());
        let fresh: Vec<Sp<Notification>> = current
            .iter()
            .filter(|n| !s.notified.iter().any(|w| w.points_to(&***n)))
            .cloned()
            .collect();
        s.notified.extend(fresh.iter().map(|n| n.downgrade()));
        fresh
    });
    for n in new {
        events::forward(Event::Notification(compositor_notification(&n)));
    }
}

/// Whether the registered shell shows the compositor's notifications itself
/// (`ShellFeatures::notifications`): the overlay stays off then.
pub fn shell_shows_notifications() -> bool {
    G_EMBED_MANAGER.try_pin().is_some_and(|mgr| {
        mgr.active()
            && mgr
                .registration
                .borrow()
                .as_ref()
                .is_some_and(|r| r.features.notifications)
    })
}

/// The contract's form of a notification.
fn compositor_notification(n: &Notification) -> CompositorNotification {
    use crate::shared_defs::Icons;
    let icon = match n.icon() {
        Icons::Warning => NotificationIcon::Warning,
        Icons::Info => NotificationIcon::Info,
        Icons::Hint => NotificationIcon::Hint,
        Icons::Error => NotificationIcon::Error,
        Icons::Confused => NotificationIcon::Confused,
        Icons::Ok => NotificationIcon::Ok,
        Icons::None => NotificationIcon::None,
    };
    let mut out = CompositorNotification::new(
        n.text(),
        icon,
        Duration::from_secs_f64(f64::from(n.time_ms().max(0.0)) / 1000.0),
    );
    let c = n.color();
    let channel = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    out.color = (channel(c.a) << 24) | (channel(c.r) << 16) | (channel(c.g) << 8) | channel(c.b);
    out.font_size = n.font_size();
    out
}

// --------------------------------------------------------------------- //
// Outputs and the shell going

/// Forgets outputs that went; their frames still waiting are discarded.
fn prune_outputs() {
    let gone: Vec<(i64, Vec<u64>)> = with_state(|s| {
        s.frames_wanted.retain(|_, monitor| monitor.valid());
        let ids: Vec<i64> = s
            .outputs
            .iter()
            .filter(|(_, o)| !o.monitor.valid())
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| {
                s.outputs
                    .remove(&id)
                    .map(|o| (id, o.in_progress.into_iter().chain(o.committed).collect()))
            })
            .collect()
    });
    for (id, frames) in gone {
        for seq in frames {
            events::forward(discarded(OutputId(id), seq));
        }
    }
}

/// What goes with the shell object (hyperwm-embed, "Isolation"): its images
/// (no `ImageReleased`), its frames still waiting for presentation; then
/// the GPU finishes every submission on the shared queue (the compositor's
/// and the shell's), so that the shell object's `Drop` may destroy its
/// Vulkan objects. Its elements went with the committed scene before.
pub(crate) fn drop_shell_render() {
    let (images, batches) = with_state(|s| {
        s.generation += 1;
        s.replaced.clear();
        s.notified.clear();
        // The requests of the shell object that went die with it.
        s.frames_wanted.clear();
        for o in s.outputs.values_mut() {
            o.in_progress = None;
            o.committed.clear();
            o.added_layers.clear();
        }
        (
            std::mem::take(&mut s.images),
            std::mem::take(&mut s.in_flight),
        )
    });
    drop(images);
    // Its elements are gone from every output.
    lock_changed();
    let Some(vkimpl) = G_VULKAN.try_pin() else {
        return;
    };
    // The renderer's submissions (and what they keep alive, the views of the
    // shell's images among it) finish and go.
    vkimpl.finish();
    let context = vkimpl.context();
    drop(vkimpl);
    if let Err(e) = context.wait_idle() {
        crate::log!(Err, "embed: waiting for the shared queue failed: {}", e);
    }
    let device = context.device();
    for batch in batches {
        // SAFETY: the device is idle; nothing waits on the fence.
        unsafe { device.destroy_fence(batch.fence, None) };
    }
}

/// Drops something the shell returned (its `Drop` is shell code).
fn drop_shell_value<T: 'static>(value: T) {
    if isolation::run_isolated(move || drop(value)).is_none() {
        crate::log!(Err, "embed: dropping a value of the shell panicked");
    }
}

/// The frame state of an output (tests): the last sequence handed out and
/// the frames waiting for their presentation.
pub fn output_frames(output: OutputId) -> Option<(u64, Option<u64>, Vec<u64>)> {
    with_state(|s| {
        s.outputs.get(&output.0).map(|o| {
            (
                o.sequence,
                o.in_progress,
                o.committed.iter().copied().collect(),
            )
        })
    })
}
