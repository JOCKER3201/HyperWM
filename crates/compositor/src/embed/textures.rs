// HyperWM: the window textures the shell reads on
// the Vulkan device the compositor shares with HyperTK (hyperwm-embed's
// `render` module: `Host::window_texture`, `Host::watch_window_texture`,
// `Event::WindowTextureUpdated`). The shell's own images are
// `crate::embed::render`'s.
//
// Owner (fleet Picture and tools): unit embed-render; docs/PICTURE.md section
// "The embedded shell's drawing". A window texture is the texture of the
// window's main surface (the surface state's texture), read with
// `render::vk::vk_texture::texture_image`.
//
// A window's generation counts the buffers its main surface committed since
// the shell first asked for it (`window_texture` or `watch_window_texture`).
// While the shell watches the window, each new buffer is announced once the
// renderer has submitted what it recorded for it (shm uploads go into the
// renderer's command stream): the announcement waits for the event loop's
// next idle point and flushes the renderer first, so that the shell's later
// submissions on the shared queue read the new content (`ImageSync::
// QueueOrder`).

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::mem::ManuallyDrop;

use hyperwm_embed::color::ColorDescription;
use hyperwm_embed::render::{ImageSync, WindowTexture};
use hyperwm_embed::{Event, HostError, WindowId};
use hyperwm_utils::memory::Wp;
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::embed::events;
use crate::embed::model::find_window;
use crate::embed::registration::G_EMBED_MANAGER;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::vk::vk_texture::texture_image;
use crate::render::vulkan::G_VULKAN;

/// A window whose buffers are counted.
struct Tracked {
    window: WindowWp,
    surface: Wp<WlSurfaceResource>,
    generation: u64,
    watched: bool,
    /// An announcement waits for the next idle point.
    announce_pending: bool,
    _commit: ListenerHandle,
}

#[derive(Default)]
struct Textures {
    tracked: BTreeMap<WindowId, Tracked>,
    /// An idle callback announces the pending generations.
    announcing: bool,
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md
    // section 5); the shell's watches go in `drop_shell_textures`.
    static TEXTURES: ManuallyDrop<RefCell<Textures>> = ManuallyDrop::new(RefCell::new(Textures::default()));
}

fn with_textures<R>(f: impl FnOnce(&mut Textures) -> R) -> R {
    TEXTURES.with(|t| f(&mut t.borrow_mut()))
}

/// The window's main surface, null without one.
fn main_surface(window: &WindowSp) -> hyperwm_utils::memory::Sp<WlSurfaceResource> {
    let surface = window.wl_surface();
    if !surface.valid() {
        return hyperwm_utils::memory::Sp::null();
    }
    surface.resource()
}

/// Starts counting the buffers of `window` (once); false when it has no
/// surface.
fn ensure_tracked(id: WindowId, window: &WindowSp) -> bool {
    let surface = main_surface(window);
    if !surface.valid() {
        return false;
    }
    let known = with_textures(|t| {
        t.tracked
            .get(&id)
            .is_some_and(|tr| tr.window.valid() && tr.surface == surface.downgrade())
    });
    if known {
        return true;
    }
    let weak = surface.downgrade();
    let commit = surface.events.commit.listen(move |_| {
        if let Some(surface) = weak.try_pin() {
            on_commit(id, &surface);
        }
    });
    let old = with_textures(|t| {
        t.tracked.insert(
            id,
            Tracked {
                window: window.downgrade(),
                surface: surface.downgrade(),
                generation: 0,
                watched: false,
                announce_pending: false,
                _commit: commit,
            },
        )
    });
    drop(old);
    true
}

/// A commit of a tracked window's main surface: a new buffer is a new
/// generation, announced while the shell watches the window.
fn on_commit(id: WindowId, surface: &WlSurfaceResource) {
    if !surface.current.borrow().updated.buffer {
        return;
    }
    let schedule = with_textures(|t| {
        let Some(tr) = t.tracked.get_mut(&id) else {
            return false;
        };
        tr.generation += 1;
        if !tr.watched {
            return false;
        }
        tr.announce_pending = true;
        !std::mem::replace(&mut t.announcing, true)
    });
    if !schedule {
        return;
    }
    match G_EVENT_LOOP_MANAGER.try_pin() {
        Some(manager) => {
            manager.do_later(announce);
        }
        None => announce(),
    }
}

/// Announces the pending generations (`Event::WindowTextureUpdated`), after
/// the renderer submitted what it recorded for them.
fn announce() {
    let pending: Vec<(WindowId, u64)> = with_textures(|t| {
        t.announcing = false;
        t.tracked
            .iter_mut()
            .filter(|(_, tr)| tr.announce_pending)
            .map(|(id, tr)| {
                tr.announce_pending = false;
                (*id, tr.generation)
            })
            .collect()
    });
    if pending.is_empty() {
        return;
    }
    flush_renderer();
    for (window, generation) in pending {
        events::forward(Event::WindowTextureUpdated { window, generation });
    }
}

/// Submits what the renderer recorded outside a frame (uploads), so that
/// later submissions on the shared queue are ordered after it.
fn flush_renderer() {
    if let Some(vkimpl) = G_VULKAN.try_pin() {
        vkimpl.flush(None, None);
    }
}

/// `Host::window_texture`: the current buffer of a window as an image on
/// the shared device.
pub fn window_texture(id: WindowId) -> Option<WindowTexture> {
    let window = find_window(id);
    if !window.valid() || !window.mapped() {
        return None;
    }
    if !ensure_tracked(id, &window) {
        return None;
    }
    let surface = main_surface(&window);
    let texture = surface.current.borrow().texture.clone();
    if !texture.valid() {
        return None;
    }
    let (image, format, width, height, layout) = texture_image(&texture)?;
    // Uploads recorded for it reach the queue before the shell's reads.
    flush_renderer();
    let generation = with_textures(|t| t.tracked.get(&id).map_or(0, |tr| tr.generation));
    let mut out = WindowTexture::default();
    out.window = id;
    out.image = image;
    out.format = format;
    out.width = width;
    out.height = height;
    out.layout = layout;
    out.color = surface_color(&surface);
    out.sync = ImageSync::QueueOrder;
    out.generation = generation;
    Some(out)
}

/// The colour description of a surface's content (its color-management
/// description, sRGB without one).
fn surface_color(surface: &WlSurfaceResource) -> ColorDescription {
    let Some(cm) = surface.color_management.get().try_pin() else {
        return ColorDescription::srgb();
    };
    // the description the surface holds (no copy looked up in the registry again)
    crate::embed::model::output_color_description(&cm.description())
}

pub fn watch_window_texture(id: WindowId, watch: bool) -> Result<(), HostError> {
    if G_EMBED_MANAGER.try_pin().is_none() {
        return Err(HostError::Failed("no shell is embedded".into()));
    }
    let window = find_window(id);
    if !window.valid() {
        // Stopping a watch on a window that went is fine.
        if !watch && with_textures(|t| t.tracked.remove(&id)).is_some() {
            return Ok(());
        }
        return Err(HostError::NoSuchWindow(id));
    }
    if watch {
        if !ensure_tracked(id, &window) {
            return Err(HostError::Failed(format!(
                "window 0x{:x} has no surface",
                id.0
            )));
        }
        with_textures(|t| {
            if let Some(tr) = t.tracked.get_mut(&id) {
                tr.watched = true;
            }
        });
    } else {
        with_textures(|t| {
            if let Some(tr) = t.tracked.get_mut(&id) {
                tr.watched = false;
                tr.announce_pending = false;
            }
        });
    }
    prune();
    Ok(())
}

/// Whether the shell watches `id` (tests).
pub fn is_watched(id: WindowId) -> bool {
    with_textures(|t| t.tracked.get(&id).is_some_and(|tr| tr.watched))
}

/// Forgets windows that went.
fn prune() {
    let gone: Vec<Tracked> = with_textures(|t| {
        let ids: Vec<WindowId> = t
            .tracked
            .iter()
            .filter(|(_, tr)| !tr.window.valid() || !tr.surface.valid())
            .map(|(id, _)| *id)
            .collect();
        ids.into_iter()
            .filter_map(|id| t.tracked.remove(&id))
            .collect()
    });
    drop(gone);
}

/// The shell object goes: its watches stop and the counting with them.
pub(crate) fn drop_shell_textures() {
    let old = with_textures(|t| {
        t.announcing = false;
        std::mem::take(&mut t.tracked)
    });
    drop(old);
}
