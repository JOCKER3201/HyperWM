// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
// The renderer is split by owner (docs/PICTURE.md): the assets, the
// background, the text and the lock-dead screen are
// `render::renderer_assets` (unit overlays).
//
// `Renderer` is the backend-neutral renderer (its data members and non-virtual methods), and its overridable
// methods are the trait `IRendererImpl`, held as `backend` (the Vulkan backend `render::vk_renderer::VkRenderer`, a
// test renderer in tests), because a global holds a sized type (`G_RENDERER`). Every trait method receives the
// renderer as `r`.
// `render::renderer_assets` holds the background (`render_background`, `get_background`,
// `request_background_resource`), the asset loading (`load_asset`, `resolve_asset_path`,
// `init_missing_asset_texture`, `init_assets`), the text (`render_text`), and the lock-dead screens
// (`ensure_lock_textures_rendered`, `render_session_lock_missing`, `render_monitor_background`) (unit overlays).
// `Renderer::default()` is a renderer without a backend (null `backend`): the stub earlier fleets' tests install. Its
// methods that need the backend answer as a renderer without the part does (no texture, no formats, false); its
// dmabuf import goes to an installed `IDmabufImporter` (the seam those tests use in place of a fake renderer).
// The state that outlives one call (the event bus listeners, the damage blink counter, the zoom lock, the timing
// points, the start event emitted once, the assets initialised once) is held by the renderer, so that each renderer
// (a test installs its own) starts from the initial values.
// The listeners of the constructor and the cursor ticker reach the renderer through `G_RENDERER`.
// The Vulkan backend is `render::vulkan::G_VULKAN`; the framebuffer binding guard (restores the bound framebuffer
// and the viewport) is `render::vulkan::FramebufferBindingGuard`, held by `TempFramebufferScope` and the nested
// draws.
// Software cursors and drag-and-drop icons draw into the renderer's context (`G_RENDERER.pin().context()`).
// The DRM version of the session's devices is hyperwm-drm's `drm_get_version`.
// Render stages for plugins: `Event::bus()` carries `context: true` in the render stage event while the renderer's
// context is live (event_bus.rs).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_backend::buffer::buffer::{DmabufAttrs, IBuffer};
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_drm::{DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR16161616F, DRM_FORMAT_ARGB8888};
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Mat3x3, Region, Transform, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_utils::utils::ScopeGuard;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{
    LayerSurfaceSp, MonitorSp, MonitorWp, WindowSp, WindowWp, WorkspaceSp,
};
use crate::desktop::view::focusable::focusable::IFocusable as _;
use crate::desktop::view::layer_surface::LayerAlpha;
use crate::desktop::view::popup::{Popup, PopupAlpha};
use crate::desktop::view::types::alpha_modifiable::IAlphaModifiable;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric as _};
use crate::desktop::view::view::IView as _;
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::cm::color_management::{
    NoShader, PImageDescription, TransferFunction, convert_color_rgba,
    default_srgb_image_description, linear_image_description,
};
use crate::helpers::color::ColorRgba;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::helpers::time::timer::Timer;
use crate::log;
use crate::output::damage_ring::Transaction;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::buffer::ICompositorBuffer;
use crate::rassert;
use crate::render::blur::provider::BlurContext;
use crate::render::context::{BackdropCapture, CmSettingsCacheEntry, RenderContext};
use crate::render::element_renderer::{IElementRenderer, draw_element};
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::backdrop_scope_pass_element::{
    BackdropScope, BackdropScopeAction, BackdropScopePassElement,
};
use crate::render::pass::border_pass_element::{BorderData, BorderPassElement};
use crate::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use crate::render::pass::framebuffer_element::{FramebufferElement, FramebufferElementData};
use crate::render::pass::pass::RenderPass;
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::pre_blur_element::PreBlurElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::renderer_hints_pass_element::{
    RendererHintsData, RendererHintsPassElement,
};
use crate::render::pass::shadow_pass_element::{ShadowData, ShadowPassElement};
use crate::render::pass::surface_pass_element::{SurfacePassElement, SurfaceRenderData};
use crate::render::pass::tex_pass_element::{
    DISCARD_ALPHA, MotionBlurData, TexPassElement, TexRenderData,
};
use crate::render::pass::texture_matte_element::{TextureMatteData, TextureMatteElement};
use crate::render::pass::transformed_window_pass_element::{
    TransformedWindowData, TransformedWindowPassElement,
};
use crate::render::renderbuffer::IRenderbuffer;
use crate::render::scene::monitor_scene::MonitorScene;
use crate::render::scene::scene::IScene as _;
use crate::render::scene::scene_selection::{
    ScenePopupState, SceneWindowState, scene_includes_shell, scene_selects_popup,
    scene_selects_window,
};
use crate::render::scene_resources::{SceneBufferDescription, SceneResources};
use crate::render::sync_fd_manager::ISyncFdManager;
use crate::render::texture::{ITexture, TextureBase};
use crate::render::types::{
    CmSettings, DamageTrackingModes, RenderMode, RenderModif, RenderModifData, RenderOptions,
    RenderPassMode, RenderProjectionType, RenderResult, TfRange,
};
use crate::render::window_render_presentation::{
    WindowRenderPresentation, resolve_window_snapshot_presentation,
};
use crate::shared_defs::RenderStage;

pub use crate::render::scene::scene_selection::SceneMode;

/// The last cursor data.
pub struct LastCursorData {
    pub hotspot_x: i32,
    pub hotspot_y: i32,
    /// The shape (a `wp_cursor_shape_device_v1` shape value).
    pub shape: u32,
    /// The shape previous.
    pub shape_previous: u32,
    pub switched_timer: Timer,
    pub surf: Option<Sp<WlSurface>>,
    pub name: String,
}

/// `WP_CURSOR_SHAPE_DEVICE_V1_SHAPE_DEFAULT`.
pub const CURSOR_SHAPE_DEFAULT: u32 = 1;

impl Default for LastCursorData {
    fn default() -> Self {
        LastCursorData {
            hotspot_x: 0,
            hotspot_y: 0,
            shape: CURSOR_SHAPE_DEFAULT,
            shape_previous: CURSOR_SHAPE_DEFAULT,
            switched_timer: Timer::default(),
            surf: None,
            name: String::new(),
        }
    }
}

/// The cursor hidden conditions.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CursorHiddenConditions {
    pub hidden_on_touch: bool,
    pub hidden_on_tablet: bool,
    pub hidden_on_timeout: bool,
    pub hidden_on_keyboard: bool,
}

/// The event bus listeners the constructor installs (held by the renderer, see the notes at the top of the file).
#[derive(Default)]
struct RendererListeners {
    keyboard_key: ListenerHandle,
    mouse_move: ListenerHandle,
    monitor_focused: ListenerHandle,
    window_update_rules: ListenerHandle,
}

/// The state `render_monitor` keeps between frames (held by the renderer, see the notes at the top of the file).
#[derive(Clone, Copy, Default)]
struct RenderMonitorStatics {
    render_start: SteadyTp,
    render_start_overlay: SteadyTp,
    end_render_overlay: SteadyTp,
    damage_blink_cleanup: i32,
    zoom_lock: bool,
    start_emitted: bool,
}

/// The backend-neutral renderer.
pub struct Renderer {
    /// The backend (the Vulkan backend), a test
    /// renderer in tests; null in the stub renderer earlier fleets' tests
    /// install (then the dmabuf importer stands in).
    pub backend: Up<dyn IRendererImpl>,
    /// The context.
    pub context: RenderContext,
    /// The assets' data members (`render::renderer_assets`, unit overlays).
    pub assets: crate::render::renderer_assets::RendererAssets,

    /// The most hz monitor.
    pub most_hz_monitor_: Mut<MonitorWp>,
    /// The crashing in progress.
    pub crashing_in_progress: Cell<bool>,
    /// The crashing distort.
    pub crashing_distort: Cell<f32>,
    /// The crashing loop.
    crashing_loop: Mut<Option<hyperwm_wayland_server::EventSource>>,
    /// The cursor ticker.
    pub cursor_ticker: Mut<Option<hyperwm_wayland_server::EventSource>>,
    /// The last cursor data.
    pub last_cursor_data: Mut<LastCursorData>,
    /// The failed assets no.
    pub failed_assets_no: Cell<u32>,
    /// At launch it can be set.
    pub reload_screen_shader: Cell<bool>,
    /// The global timer.
    pub global_timer: Mut<Timer>,

    /// The cursor hidden.
    cursor_hidden: Cell<bool>,
    /// The cursor hidden by condition.
    pub cursor_hidden_by_condition: Cell<bool>,
    /// The cursor has surface.
    cursor_has_surface: Cell<bool>,
    /// The nvidia.
    nvidia: Cell<bool>,
    /// The intel.
    intel: Cell<bool>,
    /// The software.
    software: Cell<bool>,
    /// The mgpu.
    mgpu: Cell<bool>,
    /// The cursor hidden conditions.
    cursor_hidden_conditions: Cell<CursorHiddenConditions>,

    /// The renderbuffers.
    renderbuffers: Mut<Vec<Sp<dyn IRenderbuffer>>>,
    /// The render unfocused.
    render_unfocused: Mut<Vec<WindowWp>>,
    /// The render unfocused timer.
    render_unfocused_timer: Mut<Sp<crate::managers::event_loop::event_loop_timer::EventLoopTimer>>,

    /// The rendering monitor.
    rendering_monitor: Cell<bool>,

    listeners: Mut<RendererListeners>,
    statics: Cell<RenderMonitorStatics>,
    /// Whether the assets were initialised (they are on the first frame).
    pub assets_initialised: Cell<bool>,
}

impl Default for Renderer {
    /// The stub renderer of earlier fleets' tests: no backend, no listeners,
    /// no timers.
    fn default() -> Self {
        Renderer {
            backend: Up::null(),
            context: RenderContext::new(),
            assets: Default::default(),
            most_hz_monitor_: Mut::new(Wp::null()),
            crashing_in_progress: Cell::new(false),
            crashing_distort: Cell::new(0.5),
            crashing_loop: Mut::new(None),
            cursor_ticker: Mut::new(None),
            last_cursor_data: Mut::new(LastCursorData::default()),
            failed_assets_no: Cell::new(0),
            reload_screen_shader: Cell::new(true),
            global_timer: Mut::new(Timer::default()),
            cursor_hidden: Cell::new(false),
            cursor_hidden_by_condition: Cell::new(false),
            cursor_has_surface: Cell::new(false),
            nvidia: Cell::new(false),
            intel: Cell::new(false),
            software: Cell::new(false),
            mgpu: Cell::new(false),
            cursor_hidden_conditions: Cell::new(CursorHiddenConditions::default()),
            renderbuffers: Mut::new(Vec::new()),
            render_unfocused: Mut::new(Vec::new()),
            render_unfocused_timer: Mut::new(Sp::null()),
            rendering_monitor: Cell::new(false),
            listeners: Mut::new(RendererListeners::default()),
            statics: Cell::new(RenderMonitorStatics::default()),
            assets_initialised: Cell::new(false),
        }
    }
}

impl Object for Renderer {}

impl Drop for Renderer {
    /// Releases the resources.
    fn drop(&mut self) {
        if let Some(ticker) = self.cursor_ticker.get_mut().take() {
            ticker.remove();
        }
        // The crash loop's event source is removed with the renderer.
        if let Some(crash) = self.crashing_loop.get_mut().take() {
            crash.remove();
        }
        if let Some(event_loop) =
            crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER.try_pin()
        {
            let timer = self.render_unfocused_timer.get_mut().clone();
            if timer.valid() {
                event_loop.remove_timer(timer);
            }
        }
    }
}

/// The cursor's hide conditions are checked every 500 ms.
fn cursor_ticker() -> i32 {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.ensure_cursor_rendering_mode();
        if let Some(ticker) = renderer.cursor_ticker.borrow().as_ref() {
            let _ = ticker.timer_update(500);
        }
    }
    0
}

/// The DRM driver name of `fd`, lowercased, with the debug line it logs.
fn drm_driver_name(fd: i32, primary: bool) -> Option<String> {
    if fd < 0 {
        return None;
    }
    // SAFETY: the descriptor belongs to the session or the compositor and
    // stays open for this call.
    let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
    let version = hyperwm_drm::xf86drm::drm_get_version(borrowed).ok()?;
    let name = version.name.to_lowercase();
    log!(
        Debug,
        "{}DRM driver information: {} v{}.{}.{} from {} description {}",
        if primary { "Primary " } else { "" },
        name,
        version.version_major,
        version.version_minor,
        version.version_patchlevel,
        version.date,
        version.desc
    );
    Some(name)
}

impl Renderer {
    /// With its backend: the renderer startup creates (`G_RENDERER`), or a test renderer.
    pub fn new(backend: Up<dyn IRendererImpl>) -> Renderer {
        use crate::compositor::G_COMPOSITOR;
        use crate::event::event_bus::bus;
        use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
        use crate::managers::event_loop::event_loop_timer::EventLoopTimer;

        let mut s = Renderer::default();
        s.backend = backend;

        s.global_timer.borrow_mut().reset();

        if let Some(compositor) = G_COMPOSITOR.try_pin() {
            let backend_handle = compositor.backend.get();
            if backend_handle.valid() && backend_handle.has_session() {
                let mut drm_devices = 0usize;
                let session = backend_handle.session.get();
                let devices = if session.valid() {
                    session.session_devices.snapshot()
                } else {
                    Vec::new()
                };
                for dev in devices {
                    let Some(name) = drm_driver_name(dev.fd.get(), false) else {
                        continue;
                    };
                    drm_devices += 1;

                    if name.contains("nvidia") {
                        s.nvidia.set(true);
                    } else if name.contains("i915") {
                        s.intel.set(true);
                    }
                }
                s.mgpu.set(drm_devices > 1);
            } else {
                log!(
                    Debug,
                    "The backend has no session, omitting full DRM node checks"
                );

                match drm_driver_name(compositor.drm.borrow().fd, true) {
                    Some(name) => {
                        if name.contains("nvidia") {
                            s.nvidia.set(true);
                        } else if name.contains("i915") {
                            s.intel.set(true);
                        }
                    }
                    None => log!(Debug, "No primary DRM driver information found"),
                }
            }
        }

        if s.nvidia.get() {
            log!(
                Warn,
                "NVIDIA detected, please remember to follow nvidia instructions on the wiki"
            );
        }

        // cursor hiding stuff

        {
            let ev = &bus().events;
            let mut listeners = s.listeners.borrow_mut();
            listeners.keyboard_key = ev.input.keyboard.key.listen(|_| {
                let Some(r) = G_RENDERER.try_pin() else {
                    return;
                };
                let mut c = r.cursor_hidden_conditions.get();
                if c.hidden_on_keyboard {
                    return;
                }

                c.hidden_on_keyboard = true;
                r.cursor_hidden_conditions.set(c);
                r.ensure_cursor_rendering_mode();
            });

            listeners.mouse_move = ev.input.mouse.move_.listen(|_| {
                let Some(r) = G_RENDERER.try_pin() else {
                    return;
                };
                let (touch, tablet) =
                    match crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin() {
                        Some(im) => (im.last_input_touch.get(), im.last_input_tablet.get()),
                        None => (false, false),
                    };
                let mut c = r.cursor_hidden_conditions.get();
                if !c.hidden_on_keyboard
                    && c.hidden_on_touch == touch
                    && c.hidden_on_tablet == tablet
                    && !c.hidden_on_timeout
                {
                    return;
                }

                c.hidden_on_keyboard = false;
                c.hidden_on_timeout = false;
                c.hidden_on_touch = touch;
                c.hidden_on_tablet = tablet;
                r.cursor_hidden_conditions.set(c);
                r.ensure_cursor_rendering_mode();
            });

            listeners.monitor_focused = ev.monitor.focused.listen(|_| {
                if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
                    event_loop.do_later(|| {
                        let active = crate::error_overlay::overlay::overlay()
                            .try_pin()
                            .is_some_and(|o| o.active());
                        if !active {
                            return;
                        }
                        use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
                        for m in crate::state::monitor_state::monitor_state().monitors() {
                            arrange_layers_for_monitor(m.id.get());
                        }
                    });
                }
            });

            listeners.window_update_rules = ev.window.update_rules.listen(|window: &WindowSp| {
                if window
                    .rule_applicator
                    .render_unfocused()
                    .borrow()
                    .value_or_default()
                    && let Some(r) = G_RENDERER.try_pin()
                {
                    r.add_window_to_render_unfocused(window.clone());
                }
            });
        }

        if let Some(compositor) = G_COMPOSITOR.try_pin()
            && let Some(event_loop) = compositor.wl_event_loop.get()
            && let Ok(ticker) = event_loop.add_timer(cursor_ticker)
        {
            let _ = ticker.timer_update(500);
            s.cursor_ticker.set(Some(ticker));
        }

        let timer = make_shared(EventLoopTimer::new(
            None,
            Rc::new(|_self_| {
                let Some(r) = G_RENDERER.try_pin() else {
                    return;
                };
                let pfps = ConfigValue::<Integer>::new("misc:render_unfocused_fps");

                if r.render_unfocused.is_empty() {
                    return;
                }

                let mut dirty = false;
                for w in r.render_unfocused.snapshot() {
                    let Some(w) = w.try_pin() else {
                        dirty = true;
                        continue;
                    };

                    let wl_surface = w.wl_surface();
                    if !wl_surface.valid()
                        || !wl_surface.resource().valid()
                        || should_render_window(&w.self_.get().lock())
                    {
                        continue;
                    }

                    wl_surface.resource().breadthfirst(&mut |surf, _offset| {
                        use crate::protocols::types::surface_state::LockReason;
                        surf.state_queue
                            .unlock_first(LockReason::FENCE | LockReason::FIFO | LockReason::TIMER);
                        surf.present_feedback(
                            &steady_now(),
                            crate::desktop::state::focus_state::focus_state().monitor(),
                            true,
                        );
                    });
                }

                if dirty {
                    r.render_unfocused.erase_if(|e| match e.try_pin() {
                        Some(e) => !e
                            .rule_applicator
                            .render_unfocused()
                            .borrow()
                            .value_or(false),
                        None => true,
                    });
                }

                if !r.render_unfocused.is_empty() {
                    let fps = pfps.get().max(1) as u64;
                    r.render_unfocused_timer
                        .pin()
                        .update_timeout(Some(std::time::Duration::from_millis(1000 / fps)));
                }
            }),
        ));
        s.render_unfocused_timer.set(timer.clone());

        if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
            event_loop.add_timer(timer);
        }

        s
    }

    /// Whether the renderer has a backend (see the notes at the top of the file).
    pub fn has_backend(&self) -> bool {
        self.backend.valid()
    }

    pub fn type_(&self) -> RendererType {
        self.backend.type_()
    }

    pub fn context(&self) -> &RenderContext {
        &self.context
    }
}

// ------------------------------------------------------------------------- //
// Damage (surface, window, monitor, box, region and mirrors).

impl Renderer {
    pub fn damage_surface(&self, surface: Sp<WlSurfaceResource>, x: f64, y: f64, scale: f64) {
        if !surface.valid() {
            return; // wut?
        }

        let wlsurf = WlSurface::from_resource(surface.clone());
        if !wlsurf.valid() {
            log!(
                Err,
                "BUG THIS: No WlSurface for surface in damage_surface!!!"
            );
            return;
        }

        let surface_box = wlsurf.get_surface_box_global();

        // hack: schedule frame events
        let has_callbacks = !surface.current.borrow().callbacks.is_empty();
        if has_callbacks
            && let Some(b) = surface_box.as_ref()
            && !b.empty()
        {
            for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
                if !m.output.get().valid() {
                    continue;
                }

                if b.overlaps(&m.logical_box()) {
                    m.schedule_frame_reason(
                        hyperwm_backend::output::output::ScheduleFrameReason::NeedsFrame,
                    );
                }
            }
        }

        let mut damage_box = wlsurf.compute_damage(surface_box);
        if damage_box.empty() {
            return;
        }

        if scale != 1.0 {
            damage_box.scale(scale as f32);
        }

        damage_box.translate(&Vector2D::new(x, y));

        let extents = damage_box.get_extents();

        let mut damage_box_for_each = Region::default();

        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            if !m.output.get().valid() {
                continue;
            }
            if !extents.overlaps(&m.logical_box()) {
                continue;
            }

            damage_box_for_each.set(&damage_box);
            let pos = m.position.get();
            damage_box_for_each
                .translate(&Vector2D::new(-pos.x, -pos.y))
                .scale(m.scale.get());

            m.add_damage_region(&damage_box_for_each);
        }

        if ConfigValue::<Integer>::new("debug:log_damage").get() != 0 {
            log!(
                Debug,
                "Damage: Surface (extents): xy: {}, {} wh: {}, {}",
                extents.x,
                extents.y,
                extents.w,
                extents.h
            );
        }
    }

    pub fn damage_window(&self, window: &WindowSp, force_full: bool) {
        use crate::desktop::view::window::window::WindowState;

        let mut window_box = window.get_full_window_bounding_box();
        let pwindowworkspace = window.workspace.get();
        if pwindowworkspace.valid()
            && pwindowworkspace.render_offset.pin().is_being_animated()
            && (window.state.get().0 & WindowState::PINNED.0) == 0
        {
            window_box.translate(&pwindowworkspace.render_offset.pin().value());
        }
        window_box.translate(&window.presentation().floating_offset());
        window_box = window.effects().transform_box_for_damage(&window_box);

        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            if force_full || self.should_render_window_on(window, &m) {
                // only damage if window is rendered on monitor
                let pos = m.position.get();
                let mut fixed_damage_box = CBox::new(
                    window_box.x - pos.x,
                    window_box.y - pos.y,
                    window_box.w,
                    window_box.h,
                );
                fixed_damage_box.scale(m.scale.get() as f64).round();
                m.add_damage_box(&fixed_damage_box);
            }
        }

        if ConfigValue::<Integer>::new("debug:log_damage").get() != 0 {
            log!(
                Debug,
                "Damage: Window ({}): xy: {}, {} wh: {}, {}",
                window.metadata().title(),
                window_box.x,
                window_box.y,
                window_box.w,
                window_box.h
            );
        }
    }

    pub fn damage_monitor(&self, monitor: &MonitorSp) {
        if !monitor.valid() || monitor.is_mirror() {
            return;
        }

        let damage_box = CBox::new(0.0, 0.0, i16::MAX as f64, i16::MAX as f64);
        monitor.add_damage_box(&damage_box);

        if ConfigValue::<Integer>::new("debug:log_damage").get() != 0 {
            log!(Debug, "Damage: Monitor {}", monitor.name.get());
        }
    }

    pub fn damage_box(&self, box_: &CBox) {
        self.damage_box_skip(box_, false);
    }

    pub fn damage_box_skip(&self, box_: &CBox, skip_frame_schedule: bool) {
        for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
            if m.is_mirror() {
                continue; // don't damage mirrors traditionally
            }

            if !skip_frame_schedule {
                let mut damage_box = box_.copy();
                damage_box
                    .translate(&(-m.position.get()))
                    .scale(m.scale.get() as f64)
                    .round();
                m.add_damage_box(&damage_box);
            }
        }

        if ConfigValue::<Integer>::new("debug:log_damage").get() != 0 {
            log!(
                Debug,
                "Damage: Box: xy: {}, {} wh: {}, {}",
                box_.x,
                box_.y,
                box_.w,
                box_.h
            );
        }
    }

    pub fn damage_box_xywh(&self, x: i32, y: i32, w: i32, h: i32) {
        let b = CBox::new(x as f64, y as f64, w as f64, h as f64);
        self.damage_box(&b);
    }

    pub fn damage_region(&self, rg: &Region) {
        let mut rects = Vec::new();
        rg.for_each_rect(|rect| {
            rects.push((rect.x1, rect.y1, rect.x2 - rect.x1, rect.y2 - rect.y1))
        });
        for (x, y, w, h) in rects {
            self.damage_box_xywh(x, y, w, h);
        }
    }

    pub fn damage_mirrors_with(&self, monitor: &MonitorSp, region: &Region) {
        for mirror in monitor.mirrors.snapshot() {
            // transform the damage here, so it won't get clipped by the monitor damage ring
            let Some(m) = mirror.try_pin() else {
                continue;
            };

            let mut transformed = region.copy();

            // we want to transform to the same box as the mirrored render
            let mts = m.transformed_size.get();
            let pts = monitor.transformed_size.get();
            let scale = (mts.x / pts.x).min(mts.y / pts.y);
            let mut monbox = CBox::new(0.0, 0.0, pts.x * scale, pts.y * scale);
            monbox.x = (mts.x - monbox.w) / 2.0;
            monbox.y = (mts.y - monbox.h) / 2.0;

            transformed.scale(scale as f32);
            transformed.translate(&Vector2D::new(monbox.x, monbox.y));

            m.add_damage_region(&transformed);

            if let Some(m) = mirror.lock().try_deref() {
                m.schedule_frame_reason(
                    hyperwm_backend::output::output::ScheduleFrameReason::Damage,
                );
            }
        }
    }
}

// ------------------------------------------------------------------------- //
// Texture creation and formats.

impl Renderer {
    /// No texture without a backend.
    pub fn create_texture_pixels(
        &self,
        drm_format: u32,
        pixels: *mut u8,
        stride: u32,
        size: &Vector2D,
        keep_data_copy: bool,
        opaque: bool,
    ) -> Sp<dyn ITexture> {
        if !self.has_backend() {
            return Sp::default();
        }
        self.backend.create_texture_pixels(
            self,
            drm_format,
            pixels,
            stride,
            size,
            keep_data_copy,
            opaque,
        )
    }

    pub fn create_texture_dmabuf(&self, attrs: &DmabufAttrs, opaque: bool) -> Sp<dyn ITexture> {
        if self.has_backend() {
            return self.backend.create_texture_dmabuf(self, attrs, opaque);
        }
        // The installed dmabuf importer stands in for the absent backend's
        // import (none installed: no texture).
        match dmabuf_importer() {
            Some(importer) => importer.create_texture(attrs, opaque),
            None => Sp::default(),
        }
    }

    /// The formats and modifiers the renderer imports.
    pub fn get_drm_formats(&self) -> Vec<DrmFormat> {
        if self.has_backend() {
            return self.backend.get_drm_formats(self);
        }
        match dmabuf_importer() {
            Some(importer) => importer.drm_formats(),
            None => Vec::new(),
        }
    }

    /// Whether this is nvidia.
    pub fn is_nvidia(&self) -> bool {
        self.nvidia.get()
    }

    /// Whether this is intel.
    pub fn is_intel(&self) -> bool {
        self.intel.get()
    }

    /// Whether this is software.
    pub fn is_software(&self) -> bool {
        self.software.get()
    }

    /// Whether this is mgpu.
    pub fn is_mgpu(&self) -> bool {
        self.mgpu.get()
    }

    /// False without a backend.
    pub fn explicit_sync_supported(&self) -> bool {
        self.has_backend() && self.backend.explicit_sync_supported(self)
    }

    /// False without a backend.
    pub fn fp16_supported(&self) -> bool {
        self.has_backend() && self.backend.fp16_supported(self)
    }

    /// Null without a backend.
    pub fn create_sync_fd_manager(&self) -> Up<dyn ISyncFdManager> {
        if !self.has_backend() {
            return Up::null();
        }
        self.backend.create_sync_fd_manager(self)
    }

    /// Null without a backend.
    pub fn create_stencil_texture(&self, width: i32, height: i32) -> Sp<dyn ITexture> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend.create_stencil_texture(self, width, height)
    }

    /// Null without a backend.
    pub fn create_fb(&self, name: &str) -> Sp<dyn IFramebuffer> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend.create_fb(self, name)
    }

    /// Null without a backend.
    pub fn create_texture(&self) -> Sp<dyn ITexture> {
        self.create_texture_empty(false)
    }

    pub fn create_texture_empty(&self, opaque: bool) -> Sp<dyn ITexture> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend.create_texture_empty(self, opaque)
    }

    pub fn create_texture_buffer(
        &self,
        buffer: Sp<dyn IBuffer>,
        keep_data_copy: bool,
    ) -> Sp<dyn ITexture> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend
            .create_texture_buffer(self, buffer, keep_data_copy)
    }

    pub fn create_texture_argb(&self, width: i32, height: i32, data: &[u8]) -> Sp<dyn ITexture> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend.create_texture_argb(self, width, height, data)
    }

    pub fn create_texture_lut3d(&self, lut3d: &[f32], n: usize) -> Sp<dyn ITexture> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend.create_texture_lut3d(self, lut3d, n)
    }

    pub fn get_drm_format_modifiers(&self, format: u32) -> Vec<u64> {
        if !self.has_backend() {
            return Vec::new();
        }
        self.backend.get_drm_format_modifiers(self, format)
    }

    /// No-op without the Vulkan implementation.
    pub fn destroy_monitor_resources(&self, monitor: MonitorWp) {
        if let Some(vk) = crate::render::vulkan::G_VULKAN.try_pin_if_alive() {
            vk.destroy_monitor_resources(monitor);
        }
    }

    pub fn disable_scissor(&self) {
        if self.has_backend() {
            self.backend.disable_scissor(self);
        }
    }

    pub fn blend(&self, enabled: bool) {
        if self.has_backend() {
            self.backend.blend(self, enabled);
        }
    }

    /// Sets the viewport.
    pub fn set_viewport(&self, x: i32, y: i32, width: i32, height: i32) {
        if self.has_backend() {
            self.backend.set_viewport(self, x, y, width, height);
        }
    }

    pub fn expand_blur_damage(&self, damage: &mut Region, multiplier: f32) {
        if self.has_backend() {
            self.backend.expand_blur_damage(self, damage, multiplier);
        }
    }

    pub fn blur_provider_is_animated(&self, ctx: &RenderContext) -> bool {
        self.has_backend() && self.backend.blur_provider_is_animated(self, ctx)
    }

    pub fn blur_provider_requires_live_blur(&self) -> bool {
        self.has_backend() && self.backend.blur_provider_requires_live_blur(self)
    }

    pub fn should_use_new_blur_optimizations(
        &self,
        ctx: &RenderContext,
        layer: LayerSurfaceSp,
        window: WindowSp,
    ) -> bool {
        if self.has_backend() {
            self.backend
                .should_use_new_blur_optimizations(self, ctx, layer, window)
        } else {
            renderer_should_use_new_blur_optimizations_base(self, ctx, layer, window)
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_shadow(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        if self.has_backend() {
            self.backend.draw_shadow(
                self,
                ctx,
                box_,
                round,
                rounding_power,
                range,
                color,
                a,
                presentation,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_shadow_lerp(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        if self.has_backend() {
            self.backend.draw_shadow_lerp(
                self,
                ctx,
                box_,
                round,
                rounding_power,
                range,
                grad1,
                grad2,
                lerp,
                a,
                presentation,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_glow(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        a: f32,
    ) {
        if self.has_backend() {
            self.backend
                .draw_glow(self, ctx, box_, round, rounding_power, range, color, a);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn draw_glow_lerp(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
    ) {
        if self.has_backend() {
            self.backend.draw_glow_lerp(
                self,
                ctx,
                box_,
                round,
                rounding_power,
                range,
                grad1,
                grad2,
                lerp,
                a,
            );
        }
    }
}

global!(
    /// Created at startup after `G_VULKAN` (compositor.rs); unset in tests that install none, where
    /// code that checks it takes the no-renderer path.
    pub static G_RENDERER: Renderer
);

/// The dmabuf part of the renderer (creating a texture from dmabuf
/// attributes, and the supported formats) as an importer a renderer
/// without a backend forwards to (see the notes at the top of the file):
/// [`VulkanDmabufImporter`] on hyperwm-vulkan, or a test's fake renderer.
pub trait IDmabufImporter {
    fn create_texture(&self, attrs: &DmabufAttrs, opaque: bool) -> Sp<dyn ITexture>;
    fn drm_formats(&self) -> Vec<DrmFormat>;
}

thread_local! {
    static DMABUF_IMPORTER: RefCell<Option<Rc<dyn IDmabufImporter>>> = const { RefCell::new(None) };
}

/// Installs (or with `None` removes) the dmabuf importer of this thread's
/// renderer without a backend.
pub fn set_dmabuf_importer(importer: Option<Rc<dyn IDmabufImporter>>) {
    let old = DMABUF_IMPORTER.with(|i| i.replace(importer));
    drop(old);
}

/// The installed dmabuf importer, if any.
pub fn dmabuf_importer() -> Option<Rc<dyn IDmabufImporter>> {
    DMABUF_IMPORTER.with(|i| i.borrow().clone())
}

/// A texture imported from a dmabuf through hyperwm-vulkan
/// (`Texture::from_dmabuf`), for [`VulkanDmabufImporter`].
pub struct VulkanDmabufTexture {
    base: TextureBase,
    /// The imported texture.
    pub texture: hyperwm_vulkan::Texture,
}

impl Object for VulkanDmabufTexture {}
hyperwm_utils::impl_castable!(VulkanDmabufTexture: dyn ITexture);

impl ITexture for VulkanDmabufTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, drm_format: u32, pixels: *mut u8, stride: u32, damage: &Region) {
        // A dmabuf texture is updated by its producer, never from pixels.
        let _ = (drm_format, pixels, stride, damage);
    }

    fn ok(&self) -> bool {
        true
    }

    fn is_dma(&self) -> bool {
        true
    }
}

/// Dmabuf import on a bare hyperwm-vulkan context (no renderer): the
/// importer of a renderer without a backend in tests.
pub struct VulkanDmabufImporter {
    /// The device textures are imported on.
    pub context: hyperwm_vulkan::Context,
}

/// The usage [`VulkanDmabufImporter`] checks modifiers for.
const VULKAN_IMPORT_USAGE: hyperwm_vulkan::vk::ImageUsageFlags =
    hyperwm_vulkan::vk::ImageUsageFlags::SAMPLED;

impl IDmabufImporter for VulkanDmabufImporter {
    fn create_texture(&self, attrs: &DmabufAttrs, opaque: bool) -> Sp<dyn ITexture> {
        use std::os::fd::BorrowedFd;

        let planes = attrs.planes.clamp(0, 4) as usize;
        let mut refs: Vec<(BorrowedFd<'_>, u32, u32)> = Vec::with_capacity(planes);
        for i in 0..planes {
            if attrs.fds[i] < 0 {
                return Sp::default();
            }
            // SAFETY: the attributes borrow descriptors their buffer keeps
            // open for the duration of this call (the backend's contract).
            let fd = unsafe { BorrowedFd::borrow_raw(attrs.fds[i]) };
            refs.push((fd, attrs.offsets[i], attrs.strides[i]));
        }
        let import = hyperwm_vulkan::DmabufImport {
            width: attrs.size.x.max(0.0) as u32,
            height: attrs.size.y.max(0.0) as u32,
            fourcc: attrs.format,
            modifier: attrs.modifier,
            planes: &refs,
        };
        match hyperwm_vulkan::Texture::from_dmabuf(&self.context, &import) {
            Ok(texture) => {
                let base = TextureBase::default();
                base.size.set(attrs.size);
                base.opaque.set(opaque);
                base.drm_format.set(attrs.format);
                upcast!(
                    make_shared(VulkanDmabufTexture { base, texture }),
                    dyn ITexture
                )
            }
            Err(_) => Sp::default(),
        }
    }

    fn drm_formats(&self) -> Vec<DrmFormat> {
        hyperwm_vulkan::format::formats()
            .iter()
            .filter_map(|info| {
                let modifiers: Vec<u64> = self
                    .context
                    .format_modifiers(info.drm, VULKAN_IMPORT_USAGE)
                    .iter()
                    .map(|m| m.modifier)
                    .collect();
                (!modifiers.is_empty()).then_some(DrmFormat {
                    drm_format: info.drm,
                    modifiers,
                })
            })
            .collect()
    }
}

// ------------------------------------------------------------------------- //
// Desktop visibility and the layer arrangement (no GPU needed).
//
// `should_render_window` (for a window, and for a window and a monitor) and `arrange_layers_for_monitor` (with `arrange_layer_array` and `apply_exclusive`) are desktop logic that needs no GPU: they are free functions the methods delegate to, so the desktop model calls them while no renderer is installed (tests of other units).

impl Renderer {
    /// The most hz monitor.
    pub fn most_hz_monitor(&self) -> MonitorSp {
        self.most_hz_monitor_.get().lock()
    }

    pub fn set_most_hz_monitor(&self, monitor: MonitorSp) {
        self.most_hz_monitor_.set(monitor.downgrade());
    }

    pub fn should_render_window(&self, window: &WindowSp) -> bool {
        should_render_window(window)
    }

    pub fn should_render_window_on(&self, window: &WindowSp, monitor: &MonitorSp) -> bool {
        should_render_window_on_monitor(window, monitor)
    }

    pub fn arrange_layers_for_monitor(&self, monitor: crate::shared_defs::MonitorId) {
        arrange_layers_for_monitor(monitor);
    }

    pub fn should_render_monitor(&self, monitor: &MonitorSp) -> bool {
        let pdamagetrackingmode = ConfigValue::<Integer>::new("debug:damage_tracking");
        let output = monitor.output.get();
        let has_changed = (output.valid() && output.output_base().needs_frame.get())
            || monitor.damage.has_changed();

        if !has_changed
            && pdamagetrackingmode.get() != DamageTrackingModes::None as i64
            && monitor.force_full_frames.get() == 0
        {
            return false;
        }

        true
    }

    fn should_render_window_in_scene(
        &self,
        window: &WindowSp,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        mode: SceneMode,
    ) -> bool {
        use crate::desktop::view::window::window::WindowState;

        if mode == SceneMode::Monitor {
            return scene_selects_window(
                mode,
                &SceneWindowState {
                    monitor_visible: self.should_render_window_on(window, monitor),
                    ..SceneWindowState::default()
                },
            );
        }

        scene_selects_window(
            mode,
            &SceneWindowState {
                mapped: window.mapped(),
                hidden: window.is_hidden(),
                belongs_to_workspace: workspace.valid() && window.workspace.get() == *workspace,
                floating: window.is_floating(),
                pinned: (window.state.get().0 & WindowState::PINNED.0) != 0,
                on_owner_monitor: window.monitor.get() == *monitor,
                ..SceneWindowState::default()
            },
        )
    }
}

/// Whether a frame draws `workspace`'s windows in the fullscreen branch of the
/// window rendering pass, which leaves out the shell's Panel layer. A fullscreen window out of reach, under the desktop for home or in the background, does not count
/// (docs/HOME.md section 3, docs/BACKGROUND.md section 3.1).
pub fn workspace_drawn_fullscreen(workspace: &WorkspaceSp) -> bool {
    crate::home::hidden_state::has_reachable_fullscreen(workspace, true)
}

/// Whether a fullscreen window covers the shell's Panel layer on `monitor`
/// (hyperwm-embed's scene order: the Panel lies over windows and `top`
/// surfaces, under fullscreen windows): an exclusive fullscreen window (not a
/// maximized one, which keeps out of the reserved areas) in reach on the open
/// special workspace, else the active one. The renderer draws the Panel layer
/// and the input side lets it take input by this one predicate
/// (docs/PICTURE.md section 4.8, docs/DESKTOP.md section 4.4).
pub fn shell_panel_covered(monitor: &MonitorSp) -> bool {
    crate::home::hidden_state::monitor_has_reachable_exclusive_fullscreen(monitor)
}

pub fn should_render_window(window: &WindowSp) -> bool {
    use crate::desktop::view::window::window::{WindowState, valid_mapped};
    use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

    if !valid_mapped(window) {
        return false;
    }

    // HyperWM: a window hidden under the desktop or in the background state is not drawn (docs/HOME.md, docs/BACKGROUND.md).
    if crate::home::hidden_state::window_hidden(window) {
        return false;
    }

    let pworkspace = window.workspace.get();

    if !pworkspace.valid() {
        return false;
    }

    if (window.state.get().0 & WindowState::PINNED.0) != 0 || pworkspace.force_rendering.get() {
        return true;
    }

    if pworkspace.valid() && pworkspace.visible() {
        return true;
    }

    for m in crate::state::monitor_state::monitor_state().monitors() {
        if pworkspace.valid()
            && pworkspace.monitor.get() == m
            && (pworkspace.render_offset.pin().is_being_animated()
                || pworkspace.alpha.pin().is_being_animated())
        {
            return true;
        }

        if m.active_special_workspace.get().valid() && window.on_special_workspace() {
            return true;
        }
    }

    false
}

#[allow(clippy::too_many_arguments)]
pub fn apply_exclusive(
    usable_area: &mut CBox,
    anchor: u32,
    exclusive: i32,
    exclusive_edge: u32,
    margin_top: i32,
    margin_right: i32,
    margin_bottom: i32,
    margin_left: i32,
) {
    use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerSurfaceV1Anchor as Anchor;

    if exclusive <= 0 {
        return;
    }

    /// Which side of the usable area an edge moves: `positive_axis` (x or
    /// y) and `negative_axis` (width or height).
    #[derive(Clone, Copy)]
    enum Axis {
        X,
        Y,
        W,
        H,
    }

    struct Edge {
        singular_anchor: u32,
        anchor_triplet: u32,
        positive_axis: Option<Axis>,
        negative_axis: Option<Axis>,
        margin: i32,
    }

    let edges = [
        // Top
        Edge {
            singular_anchor: Anchor::TOP.0,
            anchor_triplet: Anchor::LEFT.0 | Anchor::RIGHT.0 | Anchor::TOP.0,
            positive_axis: Some(Axis::Y),
            negative_axis: Some(Axis::H),
            margin: margin_top,
        },
        // Bottom
        Edge {
            singular_anchor: Anchor::BOTTOM.0,
            anchor_triplet: Anchor::LEFT.0 | Anchor::RIGHT.0 | Anchor::BOTTOM.0,
            positive_axis: None,
            negative_axis: Some(Axis::H),
            margin: margin_bottom,
        },
        // Left
        Edge {
            singular_anchor: Anchor::LEFT.0,
            anchor_triplet: Anchor::LEFT.0 | Anchor::TOP.0 | Anchor::BOTTOM.0,
            positive_axis: Some(Axis::X),
            negative_axis: Some(Axis::W),
            margin: margin_left,
        },
        // Right
        Edge {
            singular_anchor: Anchor::RIGHT.0,
            anchor_triplet: Anchor::RIGHT.0 | Anchor::TOP.0 | Anchor::BOTTOM.0,
            positive_axis: None,
            negative_axis: Some(Axis::W),
            margin: margin_right,
        },
    ];

    let bump = |area: &mut CBox, axis: Axis, delta: f64| match axis {
        Axis::X => area.x += delta,
        Axis::Y => area.y += delta,
        Axis::W => area.w += delta,
        Axis::H => area.h += delta,
    };

    for edge in &edges {
        if (exclusive_edge == edge.singular_anchor
            || anchor == edge.singular_anchor
            || anchor == edge.anchor_triplet)
            && exclusive + edge.margin > 0
        {
            let amount = (exclusive + edge.margin) as f64;
            if let Some(axis) = edge.positive_axis {
                bump(usable_area, axis, amount);
            }
            if let Some(axis) = edge.negative_axis {
                bump(usable_area, axis, -amount);
            }
            break;
        }
    }
}

pub fn arrange_layer_array(
    p_monitor: &MonitorSp,
    layer_surfaces: &[crate::desktop::desktop_types::LayerSurfaceWp],
    exclusive_zone: bool,
    usable_area: &mut CBox,
) {
    use crate::desktop::view::layer_surface::LayerFlags;
    use crate::desktop::view::types::geometric_movable::IGeometricMovable as _;
    use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerSurfaceV1Anchor as Anchor;

    let mpos = p_monitor.position.get();
    let msize = p_monitor.size.get();
    let full_area = CBox::new(mpos.x, mpos.y, msize.x, msize.y);

    for lsr in layer_surfaces {
        let Some(ls) = lsr.try_pin() else {
            continue;
        };
        if !ls.layer_surface.valid() || (ls.flags.get() & LayerFlags::DEAD).any() {
            continue;
        }

        let player = ls.layer_surface.lock();
        let pstate = player.current.get();
        if exclusive_zone != (pstate.exclusive > 0) {
            continue;
        }

        let bounds = if pstate.exclusive == -1 {
            full_area
        } else {
            *usable_area
        };

        let geometry = ls.geometry.get();
        let oldsize = Vector2D::new(geometry.w, geometry.h);

        let mut b = CBox::from_pos_size(Vector2D::default(), pstate.desired_size);
        // Horizontal axis
        let both_horiz = Anchor::LEFT.0 | Anchor::RIGHT.0;
        if b.w == 0.0 {
            b.x = bounds.x;
        } else if (pstate.anchor & both_horiz) == both_horiz {
            b.x = bounds.x + ((bounds.w / 2.0) - (b.w / 2.0));
        } else if (pstate.anchor & Anchor::LEFT.0) != 0 {
            b.x = bounds.x;
        } else if (pstate.anchor & Anchor::RIGHT.0) != 0 {
            b.x = bounds.x + (bounds.w - b.w);
        } else {
            b.x = bounds.x + ((bounds.w / 2.0) - (b.w / 2.0));
        }

        // Vertical axis
        let both_vert = Anchor::TOP.0 | Anchor::BOTTOM.0;
        if b.h == 0.0 {
            b.y = bounds.y;
        } else if (pstate.anchor & both_vert) == both_vert {
            b.y = bounds.y + ((bounds.h / 2.0) - (b.h / 2.0));
        } else if (pstate.anchor & Anchor::TOP.0) != 0 {
            b.y = bounds.y;
        } else if (pstate.anchor & Anchor::BOTTOM.0) != 0 {
            b.y = bounds.y + (bounds.h - b.h);
        } else {
            b.y = bounds.y + ((bounds.h / 2.0) - (b.h / 2.0));
        }

        // Margin
        let margin = pstate.margin;
        if b.w == 0.0 {
            b.x += margin.left;
            b.w = bounds.w - (margin.left + margin.right);
        } else if (pstate.anchor & both_horiz) == both_horiz {
            // don't apply margins
        } else if (pstate.anchor & Anchor::LEFT.0) != 0 {
            b.x += margin.left;
        } else if (pstate.anchor & Anchor::RIGHT.0) != 0 {
            b.x -= margin.right;
        }

        if b.h == 0.0 {
            b.y += margin.top;
            b.h = bounds.h - (margin.top + margin.bottom);
        } else if (pstate.anchor & both_vert) == both_vert {
            // don't apply margins
        } else if (pstate.anchor & Anchor::TOP.0) != 0 {
            b.y += margin.top;
        } else if (pstate.anchor & Anchor::BOTTOM.0) != 0 {
            b.y -= margin.bottom;
        }

        if b.w <= 0.0 || b.h <= 0.0 {
            log!(
                Err,
                "LayerSurface {:x} has a negative/zero w/h???",
                ls.self_.get().addr()
            );
            continue;
        }

        b.round(); // fix rounding errors

        ls.geometry.set(b);

        apply_exclusive(
            usable_area,
            pstate.anchor,
            pstate.exclusive,
            pstate.exclusive_edge.0,
            margin.top as i32,
            margin.right as i32,
            margin.bottom as i32,
            margin.left as i32,
        );

        if Vector2D::new(b.w, b.h) != oldsize {
            player.configure(&b.size());
        }

        ls.set_box(b);
    }
}

pub fn arrange_layers_for_monitor(monitor: crate::shared_defs::MonitorId) {
    use crate::desktop::reserved::reserved_area::{ReservedArea, ReservedDynamicType};

    // HyperWM: the layer surfaces of a kiosk program are arranged on its kiosk output, which the desktop's queries do not find (docs/KIOSK.md section 3)
    let pmonitor = crate::kiosk::kiosk_manager::monitors_with_kiosk()
        .into_iter()
        .find(|m| m.id.get() == monitor)
        .unwrap_or_default();

    if !pmonitor.valid() || pmonitor.size.get().x <= 0.0 || pmonitor.size.get().y <= 0.0 {
        return;
    }

    // Reset the reserved
    pmonitor
        .reserved_area
        .borrow_mut()
        .reset_type(ReservedDynamicType::Ls);

    let original_usable_area = pmonitor.logical_box_minus_reserved();
    let mut usable_area = original_usable_area;

    for la in &pmonitor.layer_surface_layers {
        let mut sorted = la.snapshot();
        hyperwm_utils::misc::sort_by_less(&mut sorted, |a, b| {
            let order = |l: &crate::desktop::desktop_types::LayerSurfaceWp| {
                l.pin()
                    .rule_applicator
                    .pin()
                    .order()
                    .borrow()
                    .value_or_default()
            };
            order(a) > order(b)
        });
        la.set(sorted);
    }

    for la in &pmonitor.layer_surface_layers {
        arrange_layer_array(&pmonitor, &la.snapshot(), true, &mut usable_area);
    }

    for la in &pmonitor.layer_surface_layers {
        arrange_layer_array(&pmonitor, &la.snapshot(), false, &mut usable_area);
    }

    pmonitor.reserved_area.borrow_mut().add_type_area(
        ReservedDynamicType::Ls,
        &ReservedArea::from_boxes(&original_usable_area, &usable_area),
    );

    // damage the monitor if can
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_monitor(&pmonitor);
    }

    if let Some(layout_manager) = crate::layout::layout_manager::G_LAYOUT_MANAGER.try_pin() {
        layout_manager.invalidate_monitor_geometries(pmonitor.clone());
    }

    // Added by embed-desktop (docs/DESKTOP.md section 4.12): the embedded
    // shell learns the layer-shell clients' changed exclusive zones; the
    // renderer's owner keeps this call.
    crate::embed::events::layers_arranged(&pmonitor);
    // Added by overview-glue (docs/OVERVIEW.md section 12.4.7): the overview
    // reads the monitor's work area again (a layer surface's exclusive zone,
    // the shell's reserved areas); the renderer's owner keeps this call.
    crate::overview::manager::reserved_areas_changed();
}

pub fn should_render_window_on_monitor(window: &WindowSp, monitor: &MonitorSp) -> bool {
    use crate::desktop::view::window::window::{WindowAlpha, WindowState};
    use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
    use crate::workspace::abstract_workspace::WorkspaceType;

    // HyperWM: a window hidden under the desktop or in the background state is not drawn (docs/HOME.md, docs/BACKGROUND.md).
    if crate::home::hidden_state::window_hidden(window) {
        return false;
    }

    let presentation = window.presentation();
    if !presentation.visible_on_monitor(monitor) {
        return false;
    }

    if !window.workspace.get().valid() {
        return false;
    }

    if (window.state.get().0 & WindowState::PINNED.0) != 0 {
        return true;
    }

    // if the window is being moved to a workspace that is not invisible, and the alpha is > 0.F, render it.
    if presentation.moving_from_monitor()
        && presentation
            .alpha(WindowAlpha::MoveToWorkspace)
            .pin()
            .is_being_animated()
        && presentation.alpha_value(WindowAlpha::MoveToWorkspace) > 0.0
        && window.workspace.get().valid()
        && !window.workspace.get().visible()
    {
        return true;
    }

    let pwindowworkspace = window.workspace.get();
    if pwindowworkspace.valid() && pwindowworkspace.monitor.get() == *monitor {
        if pwindowworkspace.render_offset.pin().is_being_animated()
            || pwindowworkspace.alpha.pin().is_being_animated()
            || pwindowworkspace.force_rendering.get()
        {
            return true;
        }

        // if hidden behind fullscreen
        if fullscreen_controller().has_fullscreen_workspace(&pwindowworkspace, true)
            && !window.is_allowed_over_fullscreen()
            && presentation.alpha_value(WindowAlpha::Fade)
                * presentation.alpha_value(WindowAlpha::Fullscreen)
                == 0.0
        {
            return false;
        }

        if !pwindowworkspace.render_offset.pin().is_being_animated()
            && !pwindowworkspace.alpha.pin().is_being_animated()
            && !pwindowworkspace.visible()
        {
            return false;
        }
    }

    if window.monitor.get() == *monitor {
        return true;
    }

    if (!window.workspace.get().valid() || !window.workspace.get().visible())
        && window.monitor.get() != *monitor
    {
        return false;
    }

    // if not, check if it maybe is active on a different monitor.
    if window.workspace.get().valid() && window.workspace.get().visible() && window.is_floating()
    /* tiled windows can't be multi-ws */
    {
        return !fullscreen_controller().is_fullscreen(window); // Do not draw fullscreen windows on other monitors
    }

    if monitor.active_special_workspace.get() == window.workspace.get() {
        return true;
    }

    // if window is tiled and it's flying in, don't render on other mons (for slide)
    if !window.is_floating()
        && window
            .geometric
            .position_animation()
            .pin()
            .is_being_animated()
        && presentation.animating_in()
        && window.monitor.get() != *monitor
    {
        return false;
    }

    if window
        .geometric
        .position_animation()
        .pin()
        .is_being_animated()
    {
        if pwindowworkspace.valid()
            && pwindowworkspace.type_() != WorkspaceType::Special
            && pwindowworkspace.render_offset.pin().is_being_animated()
        {
            return false;
        }
        // render window if window and monitor intersect
        // (when moving out of or through a monitor)
        let mut window_box = window.get_full_window_bounding_box();
        if pwindowworkspace.valid() && pwindowworkspace.render_offset.pin().is_being_animated() {
            window_box.translate(&pwindowworkspace.render_offset.pin().value());
        }
        window_box.translate(&presentation.floating_offset());

        let monitor_box = CBox::from_pos_size(monitor.position.get(), monitor.size.get());
        if !window_box.intersection(&monitor_box).empty()
            && (window.workspace.get() == monitor.active_workspace.get()
                || presentation.moving_from_monitor())
        {
            return true;
        }
    }

    false
}

// ------------------------------------------------------------------------- //
// The backend contract.

/// The renderer type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RendererType {
    /// The GL backend (not built in HyperWM).
    Gl = 1,
    /// The Vulkan backend.
    Vk = 2,
}

/// Binds a framebuffer for a scope and restores the context's current framebuffer and the backend's
/// bindings and viewport when dropped.
pub struct TempFramebufferScope<'a> {
    renderer: &'a Renderer,
    ctx: &'a RenderContext,
    old_fb: Sp<dyn IFramebuffer>,
    has_backend: bool,
    /// The backend's binding guard, taken before the new
    /// framebuffer is bound and dropped after `drop`'s body (as a C++ member
    /// is destroyed after the destructor's body), restoring the exact previous
    /// binding and viewport.
    _bindings: Option<crate::render::vulkan::FramebufferBindingGuard>,
}

impl<'a> TempFramebufferScope<'a> {
    /// Creates a new instance.
    pub fn new(
        renderer: &'a Renderer,
        ctx: &'a RenderContext,
        fb: Sp<dyn IFramebuffer>,
    ) -> TempFramebufferScope<'a> {
        let old_fb = ctx.data.borrow().current_fb.clone();
        let bindings = crate::render::vulkan::G_VULKAN
            .try_pin()
            .map(|vkimpl| vkimpl.binding_guard());
        let has_backend = bindings.is_some();
        renderer.bind_fb(ctx, fb);
        TempFramebufferScope {
            renderer,
            ctx,
            old_fb,
            has_backend,
            _bindings: bindings,
        }
    }
}

impl Drop for TempFramebufferScope<'_> {
    /// Releases the resources.
    fn drop(&mut self) {
        let old = std::mem::take(&mut self.old_fb);
        let replaced = std::mem::replace(&mut self.ctx.data.borrow_mut().current_fb, old.clone());
        drop(replaced);
        // With a backend, `_bindings` restores the previous binding and viewport once this body returns.
        if !self.has_backend && old.valid() {
            self.renderer.bind_fb(self.ctx, old);
        }
    }
}

/// The overridable methods of the renderer (see the notes at the top of
/// the file): what a renderer backend implements. Methods with a default
/// body use the `renderer_*_base` functions; the rest are required.
#[allow(clippy::too_many_arguments)]
pub trait IRendererImpl: hyperwm_utils::memory::Castable {
    fn type_(&self) -> RendererType;

    fn start_render_pass(&self, r: &Renderer, ctx: &RenderContext) {
        let _ = (r, ctx);
    }

    /// Runs the pass, finishes the frame and calls the callback when the GPU is done.
    fn end_render(
        &self,
        r: &Renderer,
        rendering_done_callback: Option<Box<dyn FnOnce()>>,
    ) -> RenderResult;

    fn abort_render(&self, r: &Renderer) {
        renderer_abort_render_base(r)
    }

    fn get_or_create_renderbuffer(
        &self,
        r: &Renderer,
        buffer: Sp<dyn IBuffer>,
        fmt: u32,
    ) -> Sp<dyn IRenderbuffer> {
        renderer_get_or_create_renderbuffer_base(r, buffer, fmt)
    }

    fn bind_fb(&self, r: &Renderer, ctx: &RenderContext, fb: Sp<dyn IFramebuffer>) {
        renderer_bind_fb_base(r, ctx, fb)
    }

    fn create_sync_fd_manager(&self, r: &Renderer) -> Up<dyn ISyncFdManager>;

    fn element_renderer(&self, r: &Renderer) -> Wp<dyn IElementRenderer>;

    fn create_stencil_texture(&self, r: &Renderer, width: i32, height: i32) -> Sp<dyn ITexture>;

    fn create_texture_empty(&self, r: &Renderer, opaque: bool) -> Sp<dyn ITexture>;

    fn create_texture_pixels(
        &self,
        r: &Renderer,
        drm_format: u32,
        pixels: *mut u8,
        stride: u32,
        size: &Vector2D,
        keep_data_copy: bool,
        opaque: bool,
    ) -> Sp<dyn ITexture>;

    fn create_texture_dmabuf(
        &self,
        r: &Renderer,
        attrs: &DmabufAttrs,
        opaque: bool,
    ) -> Sp<dyn ITexture>;

    /// ARGB8888 pixels (text and assets; hypertk-text and hypertk-image produce them).
    fn create_texture_argb(
        &self,
        r: &Renderer,
        width: i32,
        height: i32,
        data: &[u8],
    ) -> Sp<dyn ITexture>;

    /// An ICC profile's 3D LUT.
    fn create_texture_lut3d(&self, r: &Renderer, lut3d: &[f32], n: usize) -> Sp<dyn ITexture>;

    fn create_texture_buffer(
        &self,
        r: &Renderer,
        buffer: Sp<dyn IBuffer>,
        keep_data_copy: bool,
    ) -> Sp<dyn ITexture> {
        renderer_create_texture_buffer_base(r, buffer, keep_data_copy)
    }

    fn render_text(
        &self,
        r: &Renderer,
        text: &str,
        col: ColorRgba,
        pt: i32,
        italic: bool,
        font_family: &str,
        max_width: i32,
        weight: i32,
    ) -> Sp<dyn ITexture> {
        crate::render::renderer_assets::renderer_render_text_base(
            r,
            text,
            col,
            pt,
            italic,
            font_family,
            max_width,
            weight,
        )
    }

    fn render_text_resource(
        &self,
        r: &Renderer,
        data: crate::render::renderer_assets::TextResourceData,
    ) -> Sp<dyn ITexture> {
        crate::render::renderer_assets::renderer_render_text_resource_base(r, data)
    }

    fn should_use_new_blur_optimizations(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        layer: LayerSurfaceSp,
        window: WindowSp,
    ) -> bool {
        renderer_should_use_new_blur_optimizations_base(r, ctx, layer, window)
    }

    fn explicit_sync_supported(&self, r: &Renderer) -> bool;

    fn fp16_supported(&self, r: &Renderer) -> bool;

    /// Returns the drm formats.
    fn get_drm_formats(&self, r: &Renderer) -> Vec<DrmFormat>;

    fn get_drm_format_modifiers(&self, r: &Renderer, format: u32) -> Vec<u64>;

    fn create_fb(&self, r: &Renderer, name: &str) -> Sp<dyn IFramebuffer>;

    fn disable_scissor(&self, r: &Renderer);

    fn blend(&self, r: &Renderer, enabled: bool);

    fn draw_shadow(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        a: f32,
        presentation: &WindowRenderPresentation,
    );

    fn draw_shadow_lerp(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
        presentation: &WindowRenderPresentation,
    );

    fn draw_glow(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        a: f32,
    );

    fn draw_glow_lerp(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
    );

    /// Sets the viewport.
    fn set_viewport(&self, r: &Renderer, x: i32, y: i32, width: i32, height: i32);

    fn get_blur_texture_monitor(&self, r: &Renderer, monitor: MonitorWp) -> Sp<dyn ITexture> {
        renderer_get_blur_texture_monitor_base(r, monitor)
    }

    fn blur_framebuffer(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        source: Sp<dyn IFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<dyn IFramebuffer>;

    fn refresh_blur_provider(&self, r: &Renderer);

    fn expand_blur_damage(&self, r: &Renderer, damage: &mut Region, multiplier: f32);

    fn blur_provider_is_animated(&self, r: &Renderer, ctx: &RenderContext) -> bool;

    fn blur_provider_requires_live_blur(&self, r: &Renderer) -> bool;

    fn reload_shaders(&self, r: &Renderer, path: &str) -> bool;

    fn render_off_to_main(&self, r: &Renderer, ctx: &RenderContext, off: Sp<dyn IFramebuffer>);

    fn get_or_create_renderbuffer_internal(
        &self,
        r: &Renderer,
        buffer: Sp<dyn IBuffer>,
        fmt: u32,
    ) -> Sp<dyn IRenderbuffer>;

    /// The base refuses.
    fn begin_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        simple: bool,
    ) -> bool {
        let _ = (r, ctx, monitor, damage, simple);
        false
    }

    /// The base refuses.
    fn begin_full_fake_render_internal(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
    ) -> bool {
        let _ = (r, ctx, monitor, damage, fb, simple);
        false
    }

    /// The base does nothing.
    fn init_render(&self, r: &Renderer) {
        let _ = r;
    }

    /// The base refuses.
    fn init_render_buffer(
        &self,
        r: &Renderer,
        ctx: &RenderContext,
        buffer: Sp<dyn IBuffer>,
        fmt: u32,
    ) -> bool {
        let _ = (r, ctx, buffer, fmt);
        false
    }
}

/// The shared default body of the renderer's `abort_render`.
pub fn renderer_abort_render_base(r: &Renderer) {
    if !r.context.active() {
        return;
    }

    if r.context.swapchain_acquired.get() {
        let monitor = r.context.data.borrow().monitor.clone();
        if let Some(monitor) = monitor.try_pin() {
            let output = monitor.output.get();
            if output.valid() {
                let swapchain = output.output_base().swapchain.get();
                if swapchain.valid() {
                    swapchain.rollback();
                }
            }
        }
    }

    r.finish_render();
}

/// The shared default body of the renderer's `get_or_create_renderbuffer`.
pub fn renderer_get_or_create_renderbuffer_base(
    r: &Renderer,
    buffer: Sp<dyn IBuffer>,
    fmt: u32,
) -> Sp<dyn IRenderbuffer> {
    let found = r
        .renderbuffers
        .find(|other| other.renderbuffer_base().buffer.get().lock() == buffer);
    if let Some(found) = found {
        return found;
    }

    let buf = r
        .backend
        .get_or_create_renderbuffer_internal(r, buffer, fmt);

    if !buf.valid() || !buf.good() {
        return Sp::null();
    }

    r.renderbuffers.push(buf.clone());
    buf
}

/// The shared default body of the renderer's `bind_fb`.
pub fn renderer_bind_fb_base(r: &Renderer, ctx: &RenderContext, fb: Sp<dyn IFramebuffer>) {
    let _ = r;
    fb.bind();
    let old = std::mem::replace(&mut ctx.data.borrow_mut().current_fb, fb);
    drop(old);
}

/// The shared default body of the renderer's `create_texture_buffer`.
pub fn renderer_create_texture_buffer_base(
    r: &Renderer,
    buffer: Sp<dyn IBuffer>,
    keep_data_copy: bool,
) -> Sp<dyn ITexture> {
    if !buffer.valid() {
        return r.create_texture();
    }

    let attrs = buffer.dmabuf();

    if !attrs.success {
        // attempt shm
        let shm = buffer.shm();

        if !shm.success {
            log!(Err, "Cannot create a texture: buffer has no dmabuf or shm");
            return r.create_texture_empty(buffer.buffer_base().opaque.get());
        }

        let (pixel_data, fmt, buf_len) = buffer.begin_data_ptr(0);

        return r.create_texture_pixels(
            fmt,
            pixel_data,
            buf_len as u32,
            &shm.size,
            keep_data_copy,
            buffer.buffer_base().opaque.get(),
        );
    }

    let tex = r.create_texture_dmabuf(&attrs, buffer.buffer_base().opaque.get());

    if !tex.valid() {
        log!(Err, "Cannot create a texture: failed to create an Image");
        return r.create_texture_empty(buffer.buffer_base().opaque.get());
    }

    tex
}

/// The shared default body of the renderer's `should_use_new_blur_optimizations`.
pub fn renderer_should_use_new_blur_optimizations_base(
    r: &Renderer,
    ctx: &RenderContext,
    layer: LayerSurfaceSp,
    window: WindowSp,
) -> bool {
    let pblurnewoptimize = ConfigValue::<Integer>::new("decoration:blur:new_optimizations");
    let pblurxray = ConfigValue::<Integer>::new("decoration:blur:xray");

    let blocked = if ctx.read_only_effects() {
        !ctx.scene_resources().can_precompute_blur()
    } else {
        !r.get_blur_texture(ctx).valid()
    };
    if blocked {
        return false;
    }

    if r.blur_provider_requires_live_blur() {
        return false;
    }

    if window.valid() {
        let xray = window.rule_applicator.xray();
        let xray = xray.borrow();
        if xray.has_value() && !xray.value_or_default() {
            return false;
        }
    }

    if layer.valid()
        && layer
            .rule_applicator
            .pin()
            .xray()
            .borrow()
            .value_or_default() as i64
            == 0
    {
        return false;
    }

    if (pblurnewoptimize.get() != 0
        && window.valid()
        && !window.is_floating()
        && !window.on_special_workspace())
        || pblurxray.get() != 0
    {
        return true;
    }

    if (layer.valid()
        && layer
            .rule_applicator
            .pin()
            .xray()
            .borrow()
            .value_or_default() as i64
            == 1)
        || (window.valid() && window.rule_applicator.xray().borrow().value_or_default())
    {
        return true;
    }

    false
}

/// The shared default body of the renderer's `get_blur_texture_monitor`.
pub fn renderer_get_blur_texture_monitor_base(
    r: &Renderer,
    monitor: MonitorWp,
) -> Sp<dyn ITexture> {
    let _ = r;
    let fb = monitor.pin().resources().pin().blur_fb.clone();
    if fb.valid() {
        fb.get_texture()
    } else {
        Sp::null()
    }
}

fn should_render_popup(popup: &Sp<Popup>, workspace_scene: bool) -> bool {
    if !popup.valid() || !popup.mapped() || !popup.resource().valid() {
        return false;
    }

    scene_selects_popup(
        workspace_scene,
        &ScenePopupState {
            mapped: true,
            has_resource: true,
            alpha_visible: IAlphaModifiable::alpha_non_zero(&**popup),
            inert: popup.inert(),
            accepts_input: !workspace_scene && popup.accepts_input(),
        },
    )
}

/// A scope guard of the render entry points: when a render does not start, it aborts the render.
struct AbortRenderGuard<'a> {
    renderer: &'a Renderer,
    done: bool,
}

impl<'a> AbortRenderGuard<'a> {
    fn new(renderer: &'a Renderer) -> AbortRenderGuard<'a> {
        AbortRenderGuard {
            renderer,
            done: false,
        }
    }
}

impl Drop for AbortRenderGuard<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.renderer.abort_render();
        }
    }
}

/// The projection of the framebuffer of `monitor` at `size`.
fn get_fb_projection(monitor: &MonitorWp, size: &Vector2D) -> Mat3x3 {
    use hyperwm_protocols::wayland::WlOutputTransform;

    let monitor = monitor.pin();
    let transform = monitor.transform.get();
    if transform == WlOutputTransform::NORMAL {
        return Mat3x3::identity();
    }

    let tfmd = if transform.0 % 2 == 1 {
        Vector2D::new(size.y, size.x)
    } else {
        *size
    };
    let mut m = Mat3x3::identity();
    m.translate(&(*size / 2.0))
        .transform(crate::helpers::math::math::transform_from_wl(transform))
        .translate(&(-tfmd / 2.0));
    m
}

fn snapshot_format(monitor: &MonitorSp) -> u32 {
    if monitor.use_fp16() {
        DRM_FORMAT_ABGR16161616F
    } else {
        DRM_FORMAT_ABGR8888
    }
}

/// Whether the colour conversion goes from SDR to HDR.
fn is_sdr2hdr(
    ctx: &RenderContext,
    image_description: &crate::helpers::cm::color_management::ImageDescriptionData,
    target_image_description: &crate::helpers::cm::color_management::ImageDescriptionData,
) -> bool {
    // might be too strict
    (image_description.transfer_function == TransferFunction::Srgb
        || image_description.transfer_function == TransferFunction::Gamma22)
        && (target_image_description.transfer_function == TransferFunction::St2084Pq
            || target_image_description.transfer_function == TransferFunction::Hlg
            || (target_image_description.transfer_function == TransferFunction::ExtLinear
                && ctx
                    .data
                    .borrow()
                    .monitor
                    .pin()
                    .image_description
                    .get()
                    .pin()
                    .value()
                    .transfer_function
                    == TransferFunction::St2084Pq))
}

/// `NO_HDR_METADATA`: empty metadata for SDR.
fn no_hdr_metadata() -> hyperwm_drm::uapi::HdrOutputMetadata {
    hyperwm_drm::uapi::HdrOutputMetadata::default()
}

/// HyperWM: the content peak of an HDR image description for its HDR
/// metadata (docs/PICTURE.md): `max_cll` if the client set it, else the
/// mastering display's maximum luminance if set, else the client's
/// `luminances.max` as given, else the transfer function's default. For PQ
/// and HLG this is the tone mapping's rule
/// ([`Renderer::tonemap_content_peak`]), so the infoframe and the tone
/// mapping assume the same peak.
fn hdr_metadata_content_peak(
    settings: &crate::helpers::cm::color_management::ImageDescriptionData,
) -> f32 {
    if matches!(
        settings.transfer_function,
        TransferFunction::St2084Pq | TransferFunction::Hlg
    ) {
        Renderer::tonemap_content_peak(settings, false)
    } else if settings.max_cll > 0 {
        settings.max_cll as f32
    } else if settings.mastering_luminances.max > 0 {
        settings.mastering_luminances.max as f32
    } else if settings.luminances.max > 0 {
        settings.luminances.max as f32
    } else {
        settings.get_tf_max_luminance(-1)
    }
}

/// The HDR output metadata (the HDMI/DP infoframe) for content described by
/// `settings` on `monitor`.
///
/// HyperWM deviations (docs/PICTURE.md): the display primaries are the
/// mastering display's (ST 2086) when the description has them, else its
/// container primaries; without mastering luminances a Windows built-in
/// description (scRGB, BT2100) has no target volume, so the monitor's
/// values are sent, and any other description sends its own minimum and its
/// content peak ([`hdr_metadata_content_peak`]); the monitor fallback's
/// minimum defaults to 0.
pub fn create_hdr_metadata(
    settings: &crate::helpers::cm::color_management::ImageDescriptionData,
    monitor: &MonitorSp,
) -> hyperwm_drm::uapi::HdrOutputMetadata {
    use crate::helpers::cm::color_management::PcMasteringLuminances;
    use hyperwm_drm::uapi::{HdrChromaticity, HdrMetadataInfoframe, HdrOutputMetadata};
    use hyperwm_graphics::color::PcPrimaries;

    let eotf: u8 = match settings.transfer_function {
        // used to send primaries and luminances to the backend. ignored for now
        TransferFunction::Gamma22 | TransferFunction::Srgb => 0,
        TransferFunction::St2084Pq => 2,
        // should be Windows scRGB
        TransferFunction::ExtLinear => 2,
        // case CM_TRANSFER_FUNCTION_HLG: eotf = 3; break; TODO check display capabilities first
        _ => return no_hdr_metadata(), // empty metadata for SDR
    };

    let to_nits = |value: f64| value.round() as u16;
    let to16bit = |value: f64| (value * 50000.0).round() as u16;

    let colorimetry = if settings.mastering_primaries != PcPrimaries::default() {
        settings.mastering_primaries
    } else {
        *settings.get_primaries()
    };
    let luminances = if settings.mastering_luminances.max > 0 {
        settings.mastering_luminances
    } else if settings.is_windows {
        PcMasteringLuminances {
            min: monitor.min_luminance(0.0),
            max: monitor.max_luminance(10000) as u32,
        }
    } else {
        PcMasteringLuminances {
            min: settings.luminances.min,
            max: hdr_metadata_content_peak(settings).round() as u32,
        }
    };

    log!(
        Trace,
        "ColorManagement primaries {},{} {},{} {},{} {},{}",
        colorimetry.red.x,
        colorimetry.red.y,
        colorimetry.green.x,
        colorimetry.green.y,
        colorimetry.blue.x,
        colorimetry.blue.y,
        colorimetry.white.x,
        colorimetry.white.y
    );
    log!(
        Trace,
        "ColorManagement min {}, max {}, cll {}, fall {}",
        luminances.min,
        luminances.max,
        settings.max_cll,
        settings.max_fall
    );
    HdrOutputMetadata {
        metadata_type: 0,
        hdmi_metadata_type1: HdrMetadataInfoframe {
            eotf,
            metadata_type: 0,
            display_primaries: [
                HdrChromaticity {
                    x: to16bit(colorimetry.red.x),
                    y: to16bit(colorimetry.red.y),
                },
                HdrChromaticity {
                    x: to16bit(colorimetry.green.x),
                    y: to16bit(colorimetry.green.y),
                },
                HdrChromaticity {
                    x: to16bit(colorimetry.blue.x),
                    y: to16bit(colorimetry.blue.y),
                },
            ],
            white_point: HdrChromaticity {
                x: to16bit(colorimetry.white.x),
                y: to16bit(colorimetry.white.y),
            },
            max_display_mastering_luminance: to_nits(luminances.max as f64),
            min_display_mastering_luminance: to_nits(
                (luminances.min.max(0.0) * 10000.0) as u32 as f64,
            ),
            max_cll: to_nits(if settings.max_cll > 0 {
                settings.max_cll as f64
            } else {
                monitor.max_cll() as u32 as f64
            }),
            max_fall: to_nits(if settings.max_fall > 0 {
                settings.max_fall as f64
            } else {
                monitor.max_fall() as u32 as f64
            }),
        },
        pad: 0,
    }
}

pub fn hdr_metadata_equal(
    a: &hyperwm_drm::uapi::HdrOutputMetadata,
    b: &hyperwm_drm::uapi::HdrOutputMetadata,
) -> bool {
    if a.metadata_type != b.metadata_type {
        return false;
    }

    a.hdmi_metadata_type1 == b.hdmi_metadata_type1
}

/// The colour conversion cache's key: the colour's bits, the target image
/// description's id and what else the conversion settings read.
///
/// HyperWM: the monitor's image description and its SDR range, brightness
/// and saturation are part of the key (upstream keys only the colour and
/// the target), so two monitors that share a work buffer description, or a
/// monitor whose SDR range changed at runtime, never reuse another
/// conversion (docs/PICTURE.md).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ColorConversionKey {
    color: [u64; 4],
    target_id: u64,
    monitor_description_id: u64,
    sdr_min_luminance: u32,
    sdr_max_luminance: i32,
    sdr_brightness: u32,
    sdr_saturation: u32,
}

/// `MAX_COLOR_CONVERSION_CACHE_SIZE`.
const MAX_COLOR_CONVERSION_CACHE_SIZE: usize = 4096;

thread_local! {
    /// The color conversion cache.
    static COLOR_CONVERSION_CACHE: RefCell<std::collections::HashMap<ColorConversionKey, ColorRgba>> =
        RefCell::new(std::collections::HashMap::with_capacity(MAX_COLOR_CONVERSION_CACHE_SIZE));
}

// ------------------------------------------------------------------------- //
// The render pipeline.

#[allow(clippy::too_many_arguments)]
impl Renderer {
    pub fn render_workspace_windows_fullscreen(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        time: &SteadyTp,
    ) {
        self.render_workspace_windows_fullscreen_mode(
            ctx,
            monitor,
            workspace,
            time,
            SceneMode::Monitor,
        );
    }

    pub fn render_workspace_windows_fullscreen_mode(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        time: &SteadyTp,
        mode: SceneMode,
    ) {
        use crate::desktop::view::window::window::{WindowAlpha, WindowState};
        use crate::managers::fullscreen::fullscreen_controller::controller as fs;
        use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
        use crate::workspace::abstract_workspace::WorkspaceType;

        let mut workspace_window = WindowSp::null();
        let special = workspace.type_() == WorkspaceType::Special;
        let pinned = |w: &WindowSp| (w.state.get().0 & WindowState::PINNED.0) != 0;

        self.emit_stage(RenderStage::PreWindows, monitor, true);

        // pre-filter renderable windows once for the tiled + floating passes
        let all = crate::desktop::state::window_state::window_state().windows();
        let mut windows: Vec<WindowSp> = Vec::with_capacity(all.len());
        for w in &all {
            if !self.should_render_window_in_scene(w, monitor, workspace, mode) {
                continue;
            }

            // Workspace scenes draw pinned windows exactly once, above fullscreen.
            if mode != SceneMode::Monitor && w.is_floating() && pinned(w) {
                continue;
            }

            if w.presentation().alpha_value(WindowAlpha::Fade)
                * w.presentation().alpha_value(WindowAlpha::Fullscreen)
                == 0.0
            {
                continue;
            }

            if fs().is_fullscreen(w) {
                continue;
            }

            windows.push(w.clone());
        }

        // tiled windows that are fading out
        for w in &windows {
            if w.is_floating() {
                continue;
            }

            if special != w.on_special_workspace() {
                continue;
            }

            self.render_window(
                ctx,
                w,
                monitor,
                &w.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::All,
                false,
                false,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            crate::desktop::state::fadeout::FadeoutPlane::WindowTiled,
            workspace.clone(),
            mode,
        );

        // and floating ones too
        for w in &windows {
            if !w.is_floating() {
                continue;
            }

            if w.monitor.get() == workspace.monitor.get() && special != w.on_special_workspace() {
                continue;
            }

            if special && w.monitor.get() != workspace.monitor.get() {
                continue; // special on another are rendered as a part of the base pass
            }

            if w.is_fading_out_under_fullscreen() {
                continue; // render these over fullscreen so the fade-out is visible
            }

            self.render_window(
                ctx,
                w,
                monitor,
                &w.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::All,
                false,
                false,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            crate::desktop::state::fadeout::FadeoutPlane::WindowFloating,
            workspace.clone(),
            mode,
        );

        // TODO: this pass sucks
        for w in &all {
            if mode != SceneMode::Monitor && w.is_floating() && pinned(w) {
                continue;
            }

            let pworkspace = w.workspace.get();

            if pworkspace != *workspace || !fs().is_fullscreen(w) {
                if mode != SceneMode::Monitor {
                    continue;
                }

                if !(pworkspace.valid()
                    && (pworkspace.render_offset.pin().is_being_animated()
                        || pworkspace.alpha.pin().is_being_animated()
                        || pworkspace.force_rendering.get()))
                {
                    continue;
                }

                if w.monitor.get() != *monitor {
                    continue;
                }
            }

            if !fs().is_fullscreen(w) {
                continue;
            }

            if w.monitor.get() == workspace.monitor.get() && special != w.on_special_workspace() {
                continue;
            }

            if self.should_render_window_in_scene(w, monitor, workspace, mode) {
                self.render_window(
                    ctx,
                    w,
                    monitor,
                    &w.presentation().render_presentation_mode(mode),
                    time,
                    fs().get_fullscreen_modes_workspace(workspace, true)
                        .internal
                        != FullscreenMode::Fullscreen,
                    RenderPassMode::All,
                    false,
                    false,
                );
            }

            if w.workspace.get() != *workspace {
                continue;
            }

            workspace_window = w.clone();
        }

        if !workspace_window.valid() {
            return; // this will produce one blank frame. Oh well.
        }

        // then render windows over fullscreen.
        for w in &all {
            if mode != SceneMode::Monitor && w.is_floating() && pinned(w) {
                continue;
            }

            let should_skip_window = w.workspace.get() != workspace_window.workspace.get()
                || !w.is_floating()
                || !w.should_render_over_fullscreen()
                || !w.mapped()
                || fs().is_fullscreen(w);

            if should_skip_window {
                continue;
            }

            if mode != SceneMode::Monitor
                && !self.should_render_window_in_scene(w, monitor, workspace, mode)
            {
                continue;
            }

            let mismatched_special_workspace =
                w.monitor.get() == workspace.monitor.get() && special != w.on_special_workspace();

            if mismatched_special_workspace {
                continue;
            }

            let special_workspace_on_different_monitor =
                special && w.monitor.get() != workspace.monitor.get();

            if special_workspace_on_different_monitor {
                continue; // special on another are rendered as a part of the base pass
            }

            self.render_window(
                ctx,
                w,
                monitor,
                &w.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::All,
                false,
                false,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            crate::desktop::state::fadeout::FadeoutPlane::WindowOverFullscreen,
            workspace.clone(),
            mode,
        );
    }

    pub fn render_workspace_windows(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        time: &SteadyTp,
    ) {
        self.render_workspace_windows_mode(ctx, monitor, workspace, time, SceneMode::Monitor);
    }

    pub fn render_workspace_windows_mode(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        time: &SteadyTp,
        mode: SceneMode,
    ) {
        use crate::desktop::view::window::window::WindowState;
        use crate::workspace::abstract_workspace::WorkspaceType;

        let mut last_window = WindowSp::null();
        let special = workspace.type_() == WorkspaceType::Special;

        self.emit_stage(RenderStage::PreWindows, monitor, true);

        let all = crate::desktop::state::window_state::window_state().windows();
        let mut windows: Vec<WindowWp> = Vec::with_capacity(all.len());

        for w in &all {
            let is_not_renderable = w.is_hidden() || !w.mapped();

            if is_not_renderable {
                continue;
            }

            if !self.should_render_window_in_scene(w, monitor, workspace, mode) {
                continue;
            }

            windows.push(w.downgrade());
        }

        let ignore_special_check = |w: &WindowSp| {
            w.presentation().moving_from_monitor()
                && (w.workspace.get().valid() && !w.workspace.get().visible())
        };
        let focused = crate::desktop::state::focus_state::focus_state().window();

        // Non-floating main
        for w in windows.iter_mut() {
            let wl = w.lock();
            if !wl.valid() {
                continue;
            }
            if wl.is_floating() {
                continue; // floating are in the second pass
            }

            // some things may force us to ignore the special/not special disparity
            if !ignore_special_check(&wl) && special != wl.on_special_workspace() {
                continue;
            }

            // render active window after all others of this pass
            if wl == focused {
                last_window = wl;
                continue;
            }

            // render the bad boy
            self.render_window(
                ctx,
                &wl,
                monitor,
                &wl.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::Main,
                false,
                false,
            );
            if mode == SceneMode::Monitor {
                *w = Wp::null();
            }
        }

        if last_window.valid() {
            self.render_window(
                ctx,
                &last_window,
                monitor,
                &last_window.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::Main,
                false,
                false,
            );
        }

        last_window.reset();

        self.render_fadeouts_mode(
            ctx,
            monitor,
            crate::desktop::state::fadeout::FadeoutPlane::WindowTiled,
            workspace.clone(),
            mode,
        );

        // Non-floating popup
        for w in windows.iter_mut() {
            let wl = w.lock();
            if !wl.valid() {
                continue;
            }

            if wl.is_floating() {
                continue; // floating are in the second pass
            }

            // some things may force us to ignore the special/not special disparity
            if !ignore_special_check(&wl) && special != wl.on_special_workspace() {
                continue;
            }

            // render the bad boy
            self.render_window(
                ctx,
                &wl,
                monitor,
                &wl.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::Popup,
                false,
                false,
            );
            *w = Wp::null();
        }

        // floating on top
        for w in &windows {
            let wl = w.lock();
            if !wl.valid() {
                continue;
            }

            if !wl.is_floating() || (wl.state.get().0 & WindowState::PINNED.0) != 0 {
                continue;
            }

            // some things may force us to ignore the special/not special disparity
            if !ignore_special_check(&wl) && special != wl.on_special_workspace() {
                continue;
            }

            if special && wl.monitor.get() != workspace.monitor.get() {
                continue; // special on another are rendered as a part of the base pass
            }

            // render the bad boy
            self.render_window(
                ctx,
                &wl,
                monitor,
                &wl.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::All,
                false,
                false,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            crate::desktop::state::fadeout::FadeoutPlane::WindowFloating,
            workspace.clone(),
            mode,
        );
    }

    pub fn bind_off_main(&self, ctx: &RenderContext) -> bool {
        let framebuffer = self.get_work_buffer(ctx, None);
        if !framebuffer.valid() {
            return false;
        }
        self.bind_fb(ctx, framebuffer);
        self.draw_clear(
            ctx,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );
        true
    }

    pub fn bind_back_on_main(&self, ctx: &RenderContext) {
        let main = ctx.data.borrow().main_fb.clone();
        self.bind_fb(ctx, main);
    }

    pub fn add_pass_element(ctx: &RenderContext, element: Up<dyn IPassElement>) {
        Self::current_pass(ctx).pin().add(element);
    }

    /// Adds an element the frame draws after its copy for screen sharing and
    /// mirrored outputs (`draw_deferred_elements`): the software cursor.
    pub fn add_deferred_pass_element(ctx: &RenderContext, element: Up<dyn IPassElement>) {
        ctx.pass.add_deferred(element);
    }

    /// Draws the elements added with `add_deferred_pass_element` into the
    /// current framebuffer, in `ctx.data.damage`.
    pub fn draw_deferred_elements(&self, ctx: &RenderContext) {
        let elements = ctx.pass.take_deferred();
        if elements.is_empty() {
            return;
        }
        let damage = ctx.data.borrow().damage.clone();
        for element in &elements {
            self.draw_element(ctx, element.downgrade(), &damage);
        }
    }

    /// The pass elements go to (the main pass unless a transformed window redirected it).
    pub fn current_pass(ctx: &RenderContext) -> Wp<RenderPass> {
        let current = ctx.current_pass.get();
        if current.valid() {
            current
        } else {
            ctx.pass.downgrade()
        }
    }

    /// Routes the context's pass elements to `pass` until the guard is dropped.
    pub fn redirect_pass(ctx: &RenderContext, pass: Wp<RenderPass>) -> ScopeGuard {
        let old_pass = ctx.current_pass.replace(pass);
        let slot = ctx.current_pass.clone();
        ScopeGuard::new(move || {
            let replaced = slot.replace(old_pass);
            drop(replaced);
        })
    }

    /// The pass elements' `Up` for `add_pass_element`.
    fn element<T>(element: T) -> Up<dyn IPassElement>
    where
        T: IPassElement + Object + hyperwm_utils::memory::Castable + 'static,
    {
        upcast!(make_unique(element), dyn IPassElement)
    }

    pub fn render_window(
        &self,
        ctx: &RenderContext,
        window: &WindowSp,
        monitor: &MonitorSp,
        presentation: &WindowRenderPresentation,
        now: &SteadyTp,
        decorate: bool,
        mode: RenderPassMode,
        ignore_position: bool,
        standalone: bool,
    ) {
        use crate::desktop::view::window::window::WindowState;
        use crate::managers::fullscreen::fullscreen_controller::controller as fs;
        use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
        use seams::DecorationLayer;

        if !ctx.should_render_content(
            window
                .rule_applicator
                .no_screen_share()
                .borrow()
                .value_or_default(),
        ) {
            return;
        }

        if window.is_hidden() && !standalone {
            return;
        }

        // HyperWM: a window under the desktop or in the background state is not drawn (docs/HOME.md, docs/BACKGROUND.md).
        if !standalone && crate::home::hidden_state::window_hidden(window) {
            return;
        }

        if !standalone && !presentation.alpha_visible {
            return;
        }

        if !window.mapped() {
            return;
        }

        let workspaceoffset = presentation.workspace_offset;
        let floatingoffset = presentation.floating_offset;
        let realpos = window.position(GeometricValueType::Current) + workspaceoffset;
        let pdimaround = ConfigValue::<Float>::new("decoration:dim_around");

        let mut renderdata = SurfaceRenderData {
            monitor: monitor.downgrade(),
            when: *now,
            ..SurfaceRenderData::default()
        };
        renderdata.workspace_presentation = *presentation;
        let realsize = window.size(GeometricValueType::Current);
        let texture_box = CBox::new(
            realpos.x,
            realpos.y,
            realsize.x.max(5.0),
            realsize.y.max(5.0),
        );

        renderdata.pos.x = texture_box.x;
        renderdata.pos.y = texture_box.y;
        renderdata.w = texture_box.w;
        renderdata.h = texture_box.h;

        if ignore_position {
            renderdata.pos.x = monitor.position.get().x;
            renderdata.pos.y = monitor.position.get().y;
        } else if !ctx.read_only_effects() {
            window
                .presentation()
                .set_not_responding(window.is_not_responding());
        }

        let mut decorate = decorate;
        if standalone {
            decorate = false;
        }

        let fs_internal = fs().get_fullscreen_modes(window).internal;
        renderdata.surface = window.wl_surface().resource();
        renderdata.dont_round = fs_internal == FullscreenMode::Fullscreen;
        renderdata.fade_alpha = presentation.fade_alpha;
        renderdata.alpha = presentation.alpha;
        renderdata.decorate = decorate
            && !window.backend().traits().suggests_no_border
            && fs_internal != FullscreenMode::Fullscreen;
        renderdata.rounding = if standalone || renderdata.dont_round {
            0
        } else {
            (window.presentation().rounding() * monitor.scale.get()) as i32
        };
        renderdata.rounding_power = if standalone || renderdata.dont_round {
            2.0
        } else {
            window.presentation().rounding_power()
        };
        renderdata.blur =
            !standalone && !ctx.rendering_snapshot.get() && window.should_blur_for(presentation);
        renderdata.window = window.clone();

        if standalone {
            renderdata.alpha = 1.0;
            renderdata.fade_alpha = 1.0;
        }

        // apply opaque
        if window.rule_applicator.opaque().borrow().value_or_default() {
            renderdata.alpha = 1.0;
        }

        renderdata.window = window.clone();

        // for plugins
        ctx.data.borrow_mut().current_window = window.downgrade();

        self.emit_stage(RenderStage::PreWindow, monitor, true);

        let full_alpha = renderdata.alpha * renderdata.fade_alpha;

        if pdimaround.get() != 0.0
            && window
                .rule_applicator
                .dim_around()
                .borrow()
                .value_or_default()
            && !ctx.rendering_snapshot.get()
            && mode != RenderPassMode::Popup
        {
            let ts = ctx.data.borrow().monitor.pin().transformed_size.get();
            let monbox = CBox::new(0.0, 0.0, ts.x, ts.y);
            let data = RectData {
                color: ColorRgba::new(0.0, 0.0, 0.0, pdimaround.get() * full_alpha),
                box_: monbox,
                ..RectData::default()
            };
            Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
        }

        renderdata.pos += floatingoffset;

        // if window is floating and we have a slide animation, clip it to its full bb
        if !ignore_position
            && window.is_floating()
            && !fs().is_fullscreen(window)
            && presentation.workspace_offset_animating
            && (window.state.get().0 & WindowState::PINNED.0) == 0
        {
            let mut b = window.get_full_window_bounding_box();
            b.translate(&(-monitor.position.get() + workspaceoffset + floatingoffset));
            let mut rg = Region::from_box(&b);
            rg.scale(monitor.scale.get());
            let mut extents = rg.get_extents();
            extents.round();
            renderdata.clip_box = extents;
        }

        // render window decorations first, if not fullscreen full
        if mode == RenderPassMode::All || mode == RenderPassMode::Main {
            let transformedwindow = window.effects().has_active_transformers();
            let mut transformed_pass: Up<RenderPass> = Up::null();
            let mut pass_redirect: Option<ScopeGuard> = None;
            let window_blur = renderdata.blur;
            let window_blur_uses_live = window_blur
                && !self.should_use_new_blur_optimizations(
                    ctx,
                    LayerSurfaceSp::null(),
                    window.clone(),
                );
            let backdrop_scope = make_shared(BackdropScope::default());

            Self::add_pass_element(
                ctx,
                Self::element(BackdropScopePassElement::new(
                    BackdropScopeAction::Begin,
                    backdrop_scope.clone(),
                )),
            );

            if transformedwindow {
                transformed_pass = make_unique(RenderPass::default());
                pass_redirect = Some(Self::redirect_pass(ctx, transformed_pass.downgrade()));
                renderdata.blur = false;

                seams::pre_window_render(window, ctx, &mut renderdata);
            }

            if renderdata.decorate {
                seams::draw_decorations(
                    window,
                    ctx,
                    monitor,
                    full_alpha,
                    presentation,
                    DecorationLayer::Bottom,
                );

                seams::draw_decorations(
                    window,
                    ctx,
                    monitor,
                    full_alpha,
                    presentation,
                    DecorationLayer::Under,
                );
            }

            let pxwlusenn = ConfigValue::<Integer>::new("xwayland:use_nearest_neighbor");
            if (window.backend().is_x11() && pxwlusenn.get() != 0)
                || window
                    .rule_applicator
                    .nearest_neighbor()
                    .borrow()
                    .value_or_default()
            {
                renderdata.use_nearest_neighbor = true;
            }

            let wl_surface = window.wl_surface();
            if !transformedwindow
                && wl_surface.small()
                && !wl_surface.fill_ignore_small.get()
                && renderdata.blur
            {
                let mpos = monitor.position.get();
                let mut wb = CBox::new(
                    renderdata.pos.x - mpos.x,
                    renderdata.pos.y - mpos.y,
                    renderdata.w,
                    renderdata.h,
                );
                wb.scale(monitor.scale.get() as f64).round();
                let data = RectData {
                    color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                    box_: wb,
                    round: if renderdata.dont_round {
                        0
                    } else {
                        renderdata.rounding - 1
                    },
                    blur: true,
                    blur_a: renderdata.fade_alpha,
                    xray: self.should_use_new_blur_optimizations(
                        ctx,
                        LayerSurfaceSp::null(),
                        window.clone(),
                    ),
                    blur_pattern_box: Some(wb),
                    blur_owner: window.downgrade(),
                    workspace_presentation: *presentation,
                    ..RectData::default()
                };
                Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
                renderdata.blur = false;
            }

            renderdata.surface_counter = 0;
            let main_resource = wl_surface.resource();
            main_resource.breadthfirst(&mut |s, offset| {
                let (texture, size) = {
                    let current = s.current.borrow();
                    (current.texture.clone(), current.size)
                };
                if !texture.valid() {
                    return;
                }

                if size.x < 1.0 || size.y < 1.0 {
                    return;
                }

                renderdata.local_pos = *offset;
                renderdata.texture = texture;
                renderdata.main_surface = s == main_resource;
                renderdata.surface = s;
                Self::add_pass_element(
                    ctx,
                    Self::element(SurfacePassElement::new(renderdata.clone())),
                );
                renderdata.surface_counter += 1;
            });

            renderdata.use_nearest_neighbor = false;

            if renderdata.decorate {
                seams::draw_decorations(
                    window,
                    ctx,
                    monitor,
                    full_alpha,
                    presentation,
                    DecorationLayer::Over,
                );
            }

            if transformedwindow {
                drop(pass_redirect.take());

                let mut current_box = window.get_full_window_bounding_box();
                current_box.translate(&(workspaceoffset + floatingoffset - monitor.position.get()));
                let transformed_box = window.effects().transformed_extents(&current_box);

                let mut window_motion_blur = MotionBlurData::default();
                if !standalone && !ctx.rendering_snapshot.get() {
                    seams::amend_transformed_render_data(
                        window,
                        ctx,
                        &transformed_box,
                        &mut window_motion_blur,
                        presentation,
                    );
                }

                let mpos = monitor.position.get();
                let mut blur_box = CBox::new(
                    renderdata.pos.x - mpos.x,
                    renderdata.pos.y - mpos.y,
                    renderdata.w,
                    renderdata.h,
                );
                blur_box.scale(monitor.scale.get() as f64).round();

                Self::add_pass_element(
                    ctx,
                    Self::element(TransformedWindowPassElement::new(TransformedWindowData {
                        pass: std::mem::replace(&mut transformed_pass, Up::null()),
                        window: window.downgrade(),
                        current_box,
                        blur_box,
                        blur: window_blur,
                        blur_uses_live: window_blur_uses_live,
                        blur_a: renderdata.fade_alpha,
                        blur_round: if renderdata.dont_round {
                            0
                        } else {
                            (renderdata.rounding - 1).max(0)
                        },
                        blur_rounding_power: renderdata.rounding_power,
                        transformed_box,
                        motion_blur: window_motion_blur,
                        standalone,
                        rendering_snapshot: ctx.rendering_snapshot.get(),
                        workspace_presentation: *presentation,
                    })),
                );

                renderdata.blur = window_blur;
            }

            Self::add_pass_element(
                ctx,
                Self::element(BackdropScopePassElement::new(
                    BackdropScopeAction::End,
                    backdrop_scope,
                )),
            );
        }

        ctx.data.borrow_mut().clip_box = CBox::default();

        if mode == RenderPassMode::All || mode == RenderPassMode::Popup {
            if !window.backend().is_x11() {
                let geom = window.backend().geometry().box_;

                renderdata.pos -= geom.pos();
                renderdata.dont_round = true; // don't round popups
                renderdata.monitor = monitor.downgrade();
                renderdata.squish_oversized = false; // don't squish popups
                renderdata.popup = true;

                let pblurignorea = ConfigValue::<Float>::new("decoration:blur:popups_ignorealpha");

                let popup_head =
                    crate::desktop::view::surface_tree::popup_owner::IPopupOwner::popup_head(
                        &**window,
                    );
                renderdata.blur = !ctx.rendering_snapshot.get() && popup_head.should_blur();

                if renderdata.blur {
                    renderdata.discard_mode |= DISCARD_ALPHA;
                    renderdata.discard_opacity = pblurignorea.get();
                }

                if window
                    .rule_applicator
                    .nearest_neighbor()
                    .borrow()
                    .value_or_default()
                {
                    renderdata.use_nearest_neighbor = true;
                }

                renderdata.surface_counter = 0;
                let parent_fade_alpha = renderdata.fade_alpha;

                popup_head.breadthfirst(&mut |popup| {
                    if !should_render_popup(
                        &popup,
                        renderdata.workspace_presentation.workspace_scene,
                    ) {
                        return;
                    }

                    let pos = popup.coords_relative_to_parent();
                    let old_pos = renderdata.pos;
                    renderdata.pos += pos;
                    renderdata.fade_alpha = parent_fade_alpha
                        * IAlphaModifiable::alpha(&*popup)
                            .get(PopupAlpha::Fade as u8)
                            .pin()
                            .value();

                    popup
                        .wl_surface()
                        .resource()
                        .breadthfirst(&mut |s, offset| {
                            let (texture, size) = {
                                let current = s.current.borrow();
                                (current.texture.clone(), current.size)
                            };
                            if !texture.valid() {
                                return;
                            }

                            if size.x < 1.0 || size.y < 1.0 {
                                return;
                            }

                            renderdata.local_pos = *offset;
                            renderdata.texture = texture;
                            renderdata.surface = s;
                            renderdata.main_surface = false;
                            Self::add_pass_element(
                                ctx,
                                Self::element(SurfacePassElement::new(renderdata.clone())),
                            );
                            renderdata.surface_counter += 1;
                        });

                    renderdata.pos = old_pos;
                });

                renderdata.fade_alpha = parent_fade_alpha;
                renderdata.alpha = 1.0;
            }

            if decorate {
                seams::draw_decorations(
                    window,
                    ctx,
                    monitor,
                    full_alpha,
                    presentation,
                    DecorationLayer::Overlay,
                );
            }
        }

        self.emit_stage(RenderStage::PostWindow, monitor, true);

        ctx.data.borrow_mut().current_window = Wp::null();
    }

    pub fn draw_element(
        &self,
        ctx: &RenderContext,
        element: Wp<dyn IPassElement>,
        damage: &Region,
    ) {
        crate::assert_or_abort!(element.valid());
        if !element.valid() {
            return;
        }

        let er = self.element_renderer();
        draw_element(&*er.pin(), ctx, element, damage);
    }

    /// Draws a temporary pass element with the element renderer.
    fn draw_temporary(&self, ctx: &RenderContext, element: Up<dyn IPassElement>, damage: &Region) {
        let er = self.element_renderer();
        draw_element(&*er.pin(), ctx, element.downgrade(), damage);
    }

    pub fn draw_border(&self, ctx: &RenderContext, data: &BorderData, damage: &Region) {
        self.draw_temporary(
            ctx,
            Self::element(BorderPassElement::new(data.clone())),
            damage,
        );
    }

    pub fn draw_clear(&self, ctx: &RenderContext, data: &ClearData, damage: &Region) {
        self.draw_temporary(ctx, Self::element(ClearPassElement::new(*data)), damage);
    }

    pub fn draw_framebuffer(
        &self,
        ctx: &RenderContext,
        data: &FramebufferElementData,
        damage: &Region,
    ) {
        self.draw_temporary(ctx, Self::element(FramebufferElement::new(*data)), damage);
    }

    pub fn draw_rect(&self, ctx: &RenderContext, data: &RectData, damage: &Region) {
        self.draw_temporary(
            ctx,
            Self::element(RectPassElement::new(data.clone())),
            damage,
        );
    }

    pub fn draw_renderer_hints(
        &self,
        ctx: &RenderContext,
        data: &RendererHintsData,
        damage: &Region,
    ) {
        self.draw_temporary(
            ctx,
            Self::element(RendererHintsPassElement::new(data.clone())),
            damage,
        );
    }

    pub fn draw_shadow_data(&self, ctx: &RenderContext, data: &ShadowData, damage: &Region) {
        self.draw_temporary(
            ctx,
            Self::element(ShadowPassElement::new(data.clone())),
            damage,
        );
    }

    pub fn draw_tex(&self, ctx: &RenderContext, data: &TexRenderData, damage: &Region) {
        self.draw_temporary(
            ctx,
            Self::element(TexPassElement::new(data.clone())),
            damage,
        );
    }

    pub fn draw_surface(&self, ctx: &RenderContext, data: &SurfaceRenderData, damage: &Region) {
        self.draw_temporary(
            ctx,
            Self::element(SurfacePassElement::new(data.clone())),
            damage,
        );
    }

    pub fn draw_texture_matte(
        &self,
        ctx: &RenderContext,
        data: &TextureMatteData,
        damage: &Region,
    ) {
        self.draw_temporary(
            ctx,
            Self::element(TextureMatteElement::new(data.clone())),
            damage,
        );
    }

    pub fn bind_fb(&self, ctx: &RenderContext, fb: Sp<dyn IFramebuffer>) {
        if self.has_backend() {
            self.backend.bind_fb(self, ctx, fb)
        } else {
            renderer_bind_fb_base(self, ctx, fb)
        }
    }

    /// Restores the current framebuffer and the backend's bindings and viewport only, not other
    /// draw state.
    pub fn bind_temp_fb<'a>(
        &'a self,
        ctx: &'a RenderContext,
        fb: Sp<dyn IFramebuffer>,
    ) -> TempFramebufferScope<'a> {
        TempFramebufferScope::new(self, ctx, fb)
    }

    pub fn element_renderer(&self) -> Wp<dyn IElementRenderer> {
        self.backend.element_renderer(self)
    }

    pub fn pre_blur_queued(&self, monitor: MonitorWp) -> bool {
        let pblurnewoptimize = ConfigValue::<Integer>::new("decoration:blur:new_optimizations");
        let pblur = ConfigValue::<Integer>::new("decoration:blur:enabled");

        let Some(monitor) = monitor.try_pin() else {
            return false;
        };
        monitor.blur_fb_dirty.get()
            && pblurnewoptimize.get() != 0
            && pblur.get() != 0
            && monitor.blur_fb_should_render.get()
    }

    pub fn pre_blur_queued_ctx(&self, ctx: &RenderContext) -> bool {
        if !ctx.read_only_effects() {
            let monitor = ctx.data.borrow().monitor.clone();
            return self.pre_blur_queued(monitor);
        }

        let pblur = ConfigValue::<Integer>::new("decoration:blur:enabled");
        let resources = ctx.scene_resources();
        // Insert a conditional marker before windows. Pass analysis determines demand.
        pblur.get() != 0 && resources.blur_dirty() && resources.can_precompute_blur()
    }

    pub fn render_layer(
        &self,
        ctx: &RenderContext,
        layer: &LayerSurfaceSp,
        monitor: &MonitorSp,
        time: &SteadyTp,
        popups: bool,
        lockscreen: bool,
        workspace_scene: bool,
    ) {
        use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer as Layer;

        if !layer.valid() {
            return;
        }

        let rules = layer.rule_applicator.pin();
        if !ctx.should_render_content(rules.no_screen_share().borrow().value_or_default()) {
            return;
        }

        if !layer.mapped()
            || (!workspace_scene && !layer.accepts_input())
            || !IAlphaModifiable::alpha_non_zero(&**layer)
        {
            return;
        }

        // skip rendering based on abovelock rule and make sure to not render abovelock layers twice
        let above_lock = rules.above_lock().borrow().value_or_default() != 0;
        let locked = crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked());
        if (above_lock && !lockscreen && locked) || (lockscreen && !above_lock) {
            return;
        }

        let pdimaround = ConfigValue::<Float>::new("decoration:dim_around");
        let fade = IAlphaModifiable::alpha(&**layer)
            .get(LayerAlpha::Fade as u8)
            .pin()
            .value();

        if pdimaround.get() != 0.0
            && rules.dim_around().borrow().value_or_default()
            && !ctx.rendering_snapshot.get()
            && !popups
        {
            let ts = monitor.transformed_size.get();
            let data = RectData {
                box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                color: ColorRgba::new(0.0, 0.0, 0.0, pdimaround.get() * fade),
                ..RectData::default()
            };
            Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
        }

        let realpos = layer.position(GeometricValueType::Current);
        let realsiz = layer.size(GeometricValueType::Current);

        let mut renderdata = SurfaceRenderData {
            monitor: monitor.downgrade(),
            when: *time,
            pos: realpos,
            ..SurfaceRenderData::default()
        };
        renderdata.fade_alpha = fade;
        renderdata.blur = !ctx.rendering_snapshot.get() && layer.should_blur();
        renderdata.surface = layer.wl_surface().resource();
        renderdata.decorate = false;
        renderdata.w = realsiz.x;
        renderdata.h = realsiz.y;
        renderdata.ls = layer.clone();
        let l = layer.layer.get();
        renderdata.block_blur_optimization = l == Layer::BOTTOM.0 || l == Layer::BACKGROUND.0;

        let msize = monitor.size.get();
        let mut clip = CBox::new(0.0, 0.0, msize.x, msize.y);
        clip.scale(monitor.scale.get() as f64).round();
        renderdata.clip_box = clip;
        if renderdata.blur && rules.ignore_alpha().borrow().has_value() {
            renderdata.discard_mode |= DISCARD_ALPHA;
            renderdata.discard_opacity = rules.ignore_alpha().borrow().value_or_default();
        }

        if !popups {
            let main_resource = layer.wl_surface().resource();
            main_resource.breadthfirst(&mut |s, offset| {
                let (texture, size) = {
                    let current = s.current.borrow();
                    (current.texture.clone(), current.size)
                };
                if !texture.valid() {
                    return;
                }

                if size.x < 1.0 || size.y < 1.0 {
                    return;
                }

                renderdata.local_pos = *offset;
                renderdata.texture = texture;
                renderdata.main_surface = s == main_resource;
                renderdata.surface = s;
                Self::add_pass_element(
                    ctx,
                    Self::element(SurfacePassElement::new(renderdata.clone())),
                );
                renderdata.surface_counter += 1;
            });
        }

        renderdata.squish_oversized = false; // don't squish popups
        renderdata.dont_round = true;
        renderdata.popup = true;
        renderdata.blur = rules.blur_popups().borrow().value_or_default();
        renderdata.discard_mode &= !DISCARD_ALPHA;
        renderdata.discard_opacity = 0.0;
        if renderdata.blur && rules.ignore_alpha().borrow().has_value() {
            renderdata.discard_mode |= DISCARD_ALPHA;
            renderdata.discard_opacity = rules.ignore_alpha().borrow().value_or_default();
        }
        drop(rules);
        renderdata.surface_counter = 0;
        if popups {
            let head =
                crate::desktop::view::surface_tree::popup_owner::IPopupOwner::popup_head(&**layer);
            head.breadthfirst(&mut |popup| {
                if !should_render_popup(&popup, workspace_scene) {
                    return;
                }

                let surf = popup.wl_surface().resource();

                let (texture, size) = {
                    let current = surf.current.borrow();
                    (current.texture.clone(), current.size)
                };
                if !texture.valid() {
                    return;
                }

                if size.x < 1.0 || size.y < 1.0 {
                    return;
                }

                let pos = popup.coords_relative_to_parent();
                renderdata.local_pos = pos;
                renderdata.texture = texture;
                renderdata.surface = surf;
                renderdata.main_surface = false;
                Self::add_pass_element(
                    ctx,
                    Self::element(SurfacePassElement::new(renderdata.clone())),
                );
                renderdata.surface_counter += 1;
            });
        }
    }

    pub fn render_ime_popup(
        &self,
        ctx: &RenderContext,
        popup: &crate::managers::input::input_method_popup::InputMethodPopup,
        monitor: &MonitorSp,
        time: &SteadyTp,
    ) {
        let pos = popup.global_box().pos();

        let mut renderdata = SurfaceRenderData {
            monitor: monitor.downgrade(),
            when: *time,
            pos,
            ..SurfaceRenderData::default()
        };

        let surf = popup.get_surface();

        renderdata.surface = surf.clone();
        renderdata.decorate = false;
        let size = surf.current.borrow().size;
        renderdata.w = size.x;
        renderdata.h = size.y;

        let pblur = ConfigValue::<Integer>::new("decoration:blur:enabled");
        let pblurimes = ConfigValue::<Integer>::new("decoration:blur:input_methods");
        let pblurignorea = ConfigValue::<Float>::new("decoration:blur:input_methods_ignorealpha");

        renderdata.blur = pblurimes.get() != 0 && pblur.get() != 0;
        if renderdata.blur {
            renderdata.discard_mode |= DISCARD_ALPHA;
            renderdata.discard_opacity = pblurignorea.get();
        }

        surf.breadthfirst(&mut |s, offset| {
            let (texture, size) = {
                let current = s.current.borrow();
                (current.texture.clone(), current.size)
            };
            if !texture.valid() {
                return;
            }

            if size.x < 1.0 || size.y < 1.0 {
                return;
            }

            renderdata.local_pos = *offset;
            renderdata.texture = texture;
            renderdata.main_surface = s == surf;
            renderdata.surface = s;
            Self::add_pass_element(
                ctx,
                Self::element(SurfacePassElement::new(renderdata.clone())),
            );
            renderdata.surface_counter += 1;
        });
    }

    pub fn render_session_lock_surface(
        &self,
        ctx: &RenderContext,
        surface: &Wp<crate::managers::session_lock_manager::SessionLockSurfaceEntry>,
        monitor: &MonitorSp,
        time: &SteadyTp,
    ) {
        let psessionlockxray = ConfigValue::<bool>::new("misc:session_lock_xray");
        let psessionlockblur = ConfigValue::<bool>::new("misc:session_lock_blur");

        let mut renderdata = SurfaceRenderData {
            monitor: monitor.downgrade(),
            when: *time,
            pos: monitor.position.get(),
            local_pos: monitor.position.get(),
            ..SurfaceRenderData::default()
        };

        renderdata.blur = psessionlockblur.get() && psessionlockxray.get();
        let main = surface.pin().surface.get().pin().surface();
        renderdata.surface = main.clone();
        renderdata.decorate = false;
        renderdata.w = monitor.size.get().x;
        renderdata.h = monitor.size.get().y;

        main.breadthfirst(&mut |s, offset| {
            let (texture, size) = {
                let current = s.current.borrow();
                (current.texture.clone(), current.size)
            };
            if !texture.valid() {
                return;
            }

            if size.x < 1.0 || size.y < 1.0 {
                return;
            }

            renderdata.local_pos = *offset;
            renderdata.texture = texture;
            renderdata.main_surface = s == main;
            renderdata.surface = s;
            Self::add_pass_element(
                ctx,
                Self::element(SurfacePassElement::new(renderdata.clone())),
            );
            renderdata.surface_counter += 1;
        });
    }

    /// The renderer hints of `render_all_clients_for_workspace` and `render_ime`:
    /// the translate and scale modifications, and the guard that resets them
    /// at the end of the scope.
    fn push_render_modif(
        ctx: &RenderContext,
        translate: &Vector2D,
        scale: f32,
    ) -> Option<ScopeGuard> {
        let mut rendermodifdata = RenderModifData::default();
        if *translate != Vector2D::new(0.0, 0.0) {
            rendermodifdata
                .modifs
                .push(RenderModif::Translate(*translate));
        }
        if scale != 1.0 {
            rendermodifdata.modifs.push(RenderModif::Scale(scale));
        }

        if rendermodifdata.modifs.is_empty() {
            return None;
        }

        let pass = Self::current_pass(ctx);
        pass.pin().add(Self::element(RendererHintsPassElement::new(
            RendererHintsData {
                render_modif: Some(rendermodifdata),
            },
        )));

        Some(ScopeGuard::new(move || {
            if let Some(pass) = pass.try_pin() {
                pass.add(Self::element(RendererHintsPassElement::new(
                    RendererHintsData {
                        render_modif: Some(RenderModifData::default()),
                    },
                )));
            }
        }))
    }

    pub fn render_all_clients_for_workspace(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        time: &SteadyTp,
        translate: &Vector2D,
        scale: f32,
    ) {
        self.render_all_clients_for_workspace_mode(
            ctx,
            monitor,
            workspace,
            time,
            SceneMode::Monitor,
            translate,
            scale,
        );
    }

    pub fn render_all_clients_for_workspace_mode(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        time: &SteadyTp,
        mode: SceneMode,
        translate: &Vector2D,
        scale: f32,
    ) {
        use crate::desktop::state::fadeout::FadeoutPlane;
        use crate::desktop::view::window::window::WindowState;
        use crate::workspace::abstract_workspace::WorkspaceType;
        use hyperwm_embed::scene::SceneLayer;

        let pxpmode = ConfigValue::<Integer>::new("render:xp_mode");
        let psessionlockxray = ConfigValue::<Integer>::new("misc:session_lock_xray");

        if !monitor.valid() {
            return;
        }

        if mode != SceneMode::Monitor && !workspace.valid() {
            return;
        }

        if let Some(lock) = crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER.try_pin()
            && lock.is_session_locked()
            && psessionlockxray.get() == 0
            // HyperWM: no lock surface ever covers a kiosk output (its wl_output is hidden from the locking client, and the embedded shell does not know the output), so the kiosk frame decides itself whether the lock blanks it (`kiosk::render::draw_kiosk_monitor`, docs/KIOSK.md section 5)
            && !crate::kiosk::kiosk_manager::is_kiosk_output(monitor)
        {
            // We stop to render workspaces as soon as the lockscreen was sent the "locked" or "finished" (aka denied) event.
            // In addition we make sure to stop rendering workspaces after misc:lockdead_screen_delay has passed.
            if lock.shall_consider_lock_missing() || lock.client_locked() || lock.client_denied() {
                return;
            }
        }

        let _hints = Self::push_render_modif(ctx, translate, scale);
        let empty = WorkspaceSp::null();

        if !workspace.valid() {
            // allow rendering without a workspace. In this case, just render layers.

            self.render_monitor_background(ctx, monitor, time, &empty, mode);

            self.emit_stage(RenderStage::PostWallpaper, monitor, true);

            for ls in monitor.layer_surface_layers[1].snapshot() {
                self.render_layer(ctx, &ls.lock(), monitor, time, false, false, false);
            }
            self.render_fadeouts(ctx, monitor, FadeoutPlane::LayerBottom, WorkspaceSp::null());

            for ls in monitor.layer_surface_layers[2].snapshot() {
                self.render_layer(ctx, &ls.lock(), monitor, time, false, false, false);
            }
            self.render_fadeouts(ctx, monitor, FadeoutPlane::LayerTop, WorkspaceSp::null());

            for ls in monitor.layer_surface_layers[3].snapshot() {
                self.render_layer(ctx, &ls.lock(), monitor, time, false, false, false);
            }
            self.render_fadeouts(
                ctx,
                monitor,
                FadeoutPlane::LayerOverlay,
                WorkspaceSp::null(),
            );

            return;
        }

        let shell_workspace = if mode == SceneMode::Monitor {
            WorkspaceSp::null()
        } else {
            workspace.clone()
        };
        let overview_policy = if mode == SceneMode::Monitor {
            crate::overview::render::background_policy(monitor)
        } else {
            None
        };
        // HyperWM: the overview's scene while it shows on the monitor; without a background policy (its content fades,
        // the desktop shows through) it goes over the windows (docs/OVERVIEW.md section 5).
        let mut overview_element = if mode == SceneMode::Monitor {
            seams::overview_element(monitor)
        } else {
            None
        };
        if scene_includes_shell(mode) && pxpmode.get() == 0 {
            // HyperWM: the embedded shell's Desktop layer goes over the compositor's background and under windows and
            // every layer surface, the clients' `background` surfaces included (hyperwm-embed's scene order: the
            // compositor's background, Desktop, `background` and `bottom` surfaces; docs/PICTURE.md section 4.8; the
            // input side hit-tests in this order). The output's own background is left out while the shell draws the
            // wallpaper. While the overview shows with the shell's wallpaper as the work area's background, the
            // clients' `background` surfaces are not drawn there (docs/OVERVIEW.md section 13.1 item 1).
            if mode == SceneMode::Monitor {
                if !crate::embed::render::shell_draws_wallpaper(monitor)
                    && !crate::kiosk::kiosk_manager::is_kiosk_output(monitor)
                {
                    self.render_background(ctx, monitor);
                }
                crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Desktop);
                if overview_policy
                    != Some(crate::overview::render::WorkAreaBackground::ShellWallpaper)
                {
                    for ls in monitor.layer_surface_layers[0].snapshot() {
                        self.render_layer(ctx, &ls.lock(), monitor, time, false, false, false);
                    }
                    self.render_fadeouts_mode(
                        ctx,
                        monitor,
                        FadeoutPlane::LayerBackground,
                        shell_workspace.clone(),
                        mode,
                    );
                }
            } else {
                self.render_monitor_background(ctx, monitor, time, &shell_workspace, mode);
            }

            self.emit_stage(RenderStage::PostWallpaper, monitor, true);

            // HyperWM: while the overview shows on the monitor, the work area keeps only the wallpaper its background policy names and the overview's pass element draws the scene over it (docs/OVERVIEW.md section 13.1 item 1).
            if overview_policy.is_none() {
                for ls in monitor.layer_surface_layers[1].snapshot() {
                    self.render_layer(
                        ctx,
                        &ls.lock(),
                        monitor,
                        time,
                        false,
                        false,
                        mode != SceneMode::Monitor,
                    );
                }
                self.render_fadeouts_mode(
                    ctx,
                    monitor,
                    FadeoutPlane::LayerBottom,
                    shell_workspace.clone(),
                    mode,
                );
            }
        }

        if let Some(policy) = overview_policy {
            // HyperWM: the overview replaces the workspace's windows (docs/OVERVIEW.md section 13.1 item 1, docs/PICTURE.md section 4.9):
            // the work area keeps what `policy` names (the shell's wallpaper elements, which embed::render filters, or the
            // background layer surfaces above), neither the bottom layer nor the windows are drawn, and everything above the
            // windows stays as without the overview (the shell's Panel and Raised layers, the top and overlay layers).
            let _ = policy;
            if let Some(element) = overview_element.take() {
                Self::add_pass_element(ctx, element);
            }
            self.emit_stage(RenderStage::PostWindows, monitor, true);
            for ls in monitor.layer_surface_layers[2].snapshot() {
                self.render_layer(ctx, &ls.lock(), monitor, time, false, false, false);
            }
            self.render_fadeouts_mode(
                ctx,
                monitor,
                FadeoutPlane::LayerTop,
                shell_workspace.clone(),
                mode,
            );
            // The shell's Panel layer over the `top` surfaces (hyperwm-embed's scene order).
            crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Panel);
            crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Raised);
            for ls in monitor.layer_surface_layers[3].snapshot() {
                self.render_layer(ctx, &ls.lock(), monitor, time, false, false, false);
            }
            self.render_fadeouts_mode(
                ctx,
                monitor,
                FadeoutPlane::LayerOverlay,
                shell_workspace.clone(),
                mode,
            );
            // The popups of the layers that are drawn (the bottom layer's surfaces are not).
            for (index, lsl) in monitor.layer_surface_layers.iter().enumerate() {
                if index == 1 {
                    continue;
                }
                for ls in lsl.snapshot() {
                    self.render_layer(ctx, &ls.lock(), monitor, time, true, false, false);
                }
            }
            self.render_fadeouts_mode(ctx, monitor, FadeoutPlane::Popup, shell_workspace, mode);
            crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Overlay);
            if let Some(card) = seams::overview_card_element(monitor) {
                Self::add_pass_element(ctx, card);
            }
            self.render_drag_icon(ctx, monitor, time);
            return;
        }

        // pre window pass
        if self.pre_blur_queued_ctx(ctx) {
            Self::add_pass_element(ctx, Self::element(PreBlurElement::new()));
        }

        // HyperWM: a fullscreen window out of reach (home, the background) does not make its workspace fullscreen, so
        // the Panel layer is drawn over a workspace whose fullscreen window is under the desktop (docs/HOME.md section 3,
        // docs/BACKGROUND.md section 3.1).
        let drawn_fullscreen = workspace_drawn_fullscreen(workspace);
        if drawn_fullscreen {
            self.render_workspace_windows_fullscreen_mode(ctx, monitor, workspace, time, mode);
        } else {
            self.render_workspace_windows_mode(ctx, monitor, workspace, time, mode);
        }

        // and then special
        let ts = monitor.transformed_size.get();
        let special_dim = monitor.special_dim.pin().value();
        if mode == SceneMode::Monitor && special_dim != 0.0 {
            let data = RectData {
                box_: CBox::new(
                    translate.x,
                    translate.y,
                    ts.x * scale as f64,
                    ts.y * scale as f64,
                ),
                color: ColorRgba::new(0.0, 0.0, 0.0, special_dim),
                ..RectData::default()
            };

            Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
        }

        let special_blur = monitor.special_blur.pin().value();
        if mode == SceneMode::Monitor && special_blur != 0.0 {
            let data = RectData {
                box_: CBox::new(
                    translate.x,
                    translate.y,
                    ts.x * scale as f64,
                    ts.y * scale as f64,
                ),
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                blur: true,
                blur_a: special_blur,
                ..RectData::default()
            };

            Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
        }

        // special
        if mode == SceneMode::Monitor {
            for ws in crate::state::workspace::state::state().workspaces() {
                let Some(wsp) = ws.try_pin() else {
                    continue;
                };
                if wsp.alpha.pin().value() <= 0.0 || wsp.type_() != WorkspaceType::Special {
                    continue;
                }

                let ws = ws.lock();
                if workspace_drawn_fullscreen(&ws) {
                    self.render_workspace_windows_fullscreen_mode(ctx, monitor, &ws, time, mode);
                } else {
                    self.render_workspace_windows_mode(ctx, monitor, &ws, time, mode);
                }
            }
        }

        // pinned always above
        for w in crate::desktop::state::window_state::window_state().windows() {
            if w.is_hidden() && !w.mapped() {
                continue;
            }

            if (w.state.get().0 & WindowState::PINNED.0) == 0 || !w.is_floating() {
                continue;
            }

            if !self.should_render_window_in_scene(&w, monitor, workspace, mode) {
                continue;
            }

            // render the bad boy
            self.render_window(
                ctx,
                &w,
                monitor,
                &w.presentation().render_presentation_mode(mode),
                time,
                true,
                RenderPassMode::All,
                false,
                false,
            );
        }

        if mode != SceneMode::Monitor {
            self.render_fadeouts_mode(
                ctx,
                monitor,
                FadeoutPlane::WindowPinned,
                workspace.clone(),
                mode,
            );
        }

        // HyperWM: the overview's scene over the windows while its content fades (docs/OVERVIEW.md section 5).
        if let Some(element) = overview_element.take() {
            Self::add_pass_element(ctx, element);
        }

        self.emit_stage(RenderStage::PostWindows, monitor, true);

        if !scene_includes_shell(mode) {
            self.render_fadeouts_mode(ctx, monitor, FadeoutPlane::Popup, workspace.clone(), mode);
            return;
        }

        // Render surfaces above windows for monitor
        for ls in monitor.layer_surface_layers[2].snapshot() {
            self.render_layer(
                ctx,
                &ls.lock(),
                monitor,
                time,
                false,
                false,
                mode != SceneMode::Monitor,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            FadeoutPlane::LayerTop,
            shell_workspace.clone(),
            mode,
        );

        // HyperWM: the shell's Panel layer goes over tiled and floating windows (the special workspace's and the
        // pinned ones too) and over the `top` surfaces, under fullscreen windows, which cover it as they cover the
        // `top` surfaces (hyperwm-embed's scene order; docs/PICTURE.md section 4.8; the input side hit-tests the panel
        // over the `top` surfaces).
        if mode == SceneMode::Monitor && !shell_panel_covered(monitor) {
            crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Panel);
        }

        // HyperWM: the shell's Raised layer goes over every window, under `overlay` surfaces (docs/PICTURE.md section 4.8).
        if mode == SceneMode::Monitor {
            crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Raised);
        }

        for ls in monitor.layer_surface_layers[3].snapshot() {
            self.render_layer(
                ctx,
                &ls.lock(),
                monitor,
                time,
                false,
                false,
                mode != SceneMode::Monitor,
            );
        }
        self.render_fadeouts_mode(
            ctx,
            monitor,
            FadeoutPlane::LayerOverlay,
            shell_workspace.clone(),
            mode,
        );

        for lsl in &monitor.layer_surface_layers {
            for ls in lsl.snapshot() {
                self.render_layer(
                    ctx,
                    &ls.lock(),
                    monitor,
                    time,
                    true,
                    false,
                    mode != SceneMode::Monitor,
                );
            }
        }
        self.render_fadeouts_mode(ctx, monitor, FadeoutPlane::Popup, shell_workspace, mode);

        // HyperWM: the shell's Overlay layer goes over everything but the cursor (docs/PICTURE.md section 4.8).
        if mode == SceneMode::Monitor {
            crate::embed::render::add_shell_layer(ctx, monitor, SceneLayer::Overlay);
        }

        // HyperWM: the overview's navigation card above the overlay layer (docs/PICTURE.md section 4.9).
        if mode == SceneMode::Monitor
            && let Some(card) = seams::overview_card_element(monitor)
        {
            Self::add_pass_element(ctx, card);
        }

        if mode == SceneMode::Monitor {
            self.render_drag_icon(ctx, monitor, time);
        }
    }

    pub fn render_ime(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        now: &SteadyTp,
        geometry: &CBox,
    ) {
        let mut translate = Vector2D::new(geometry.x, geometry.y);
        let ts = monitor.transformed_size.get();
        let mut scale = (geometry.w / ts.x) as f32;

        if ((geometry.w / geometry.h) - (ts.x / ts.y)).abs() >= 0.01 {
            log!(Err, "Ignoring geometry in renderIME: aspect ratio mismatch");
            scale = 1.0;
            translate = Vector2D::default();
        }

        let _hints = Self::push_render_modif(ctx, &translate, scale);

        // Render IME popups above everything
        let Some(input_manager) = crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin()
        else {
            return;
        };
        let count = input_manager.relay.input_method_popups.len();
        for i in 0..count {
            let popup = input_manager
                .relay
                .input_method_popups
                .with(|p| p.get(i).map(|p| p.downgrade()));
            let Some(popup) = popup.and_then(|p| p.try_pin()) else {
                continue;
            };
            if popup.should_be_rendered() {
                self.render_ime_popup(ctx, &popup, monitor, now);
            }
        }
    }

    /// Returns the blur texture.
    pub fn get_blur_texture(&self, ctx: &RenderContext) -> Sp<dyn ITexture> {
        let resources = ctx.scene_resources();
        if resources.valid() {
            return resources.blur_texture();
        }
        let monitor = ctx.data.borrow().monitor.clone();
        if !monitor.valid() {
            return Sp::null();
        }
        if self.has_backend() {
            self.backend.get_blur_texture_monitor(self, monitor)
        } else {
            renderer_get_blur_texture_monitor_base(self, monitor)
        }
    }

    /// Returns the work buffer.
    pub fn get_work_buffer(
        &self,
        ctx: &RenderContext,
        size: Option<Vector2D>,
    ) -> Sp<dyn IFramebuffer> {
        let monitor = ctx.data.borrow().monitor.clone();
        let resources = monitor.pin().resources();
        let resources = resources.pin();
        let scene = ctx.scene_resources();
        if scene.valid()
            && let Some(description) = scene.buffer_description().clone()
        {
            return scene.prepare_work_buffer(resources.get_unused_work_buffer_format(
                description.format,
                description.image_description,
                size,
            ));
        }

        let framebuffer = match size {
            Some(size) => resources.get_unused_work_buffer_size(&size),
            None => resources.get_unused_work_buffer(),
        };
        if scene.valid() {
            scene.prepare_work_buffer(framebuffer)
        } else {
            framebuffer
        }
    }

    pub fn render_lockscreen(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        now: &SteadyTp,
        geometry: &CBox,
    ) {
        let _ = geometry;
        let Some(lock) = crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER.try_pin()
        else {
            self.ensure_lock_textures_rendered(false);
            return;
        };

        let locked = lock.is_session_locked();
        if !locked {
            self.ensure_lock_textures_rendered(false);
            return;
        }

        let renderprimer =
            lock.shall_consider_lock_missing() || lock.client_locked() || lock.client_denied();
        if renderprimer {
            self.render_session_lock_primer(ctx, monitor);
        }

        let psls = lock.get_session_lock_surface_for_monitor(monitor.id.get() as u64);
        // HyperWM: the embedded shell's lock screen takes the lock surface's place (docs/PICTURE.md section 4.8); the lock-dead screen is not drawn while the shell holds the lock, and is drawn once the shell is gone (`owner_gone`) while the session stays locked.
        let shell_lock = lock.is_shell_locked();
        let shell_holds_lock = shell_lock && !crate::embed::registration::shell_lock_owner_gone();
        let renderlockmissing = crate::render::renderer_assets::lock_missing_wanted(
            psls.expired(),
            lock.client_denied(),
            lock.shall_consider_lock_missing(),
            shell_holds_lock,
        );

        self.ensure_lock_textures_rendered(renderlockmissing);

        if renderlockmissing {
            self.render_session_lock_missing(ctx, monitor);
        } else if psls.valid() {
            self.render_session_lock_surface(ctx, &psls, monitor, now);
            lock.on_lockscreen_rendered_on_monitor(monitor.id.get() as u64);

            // render layers and then their popups for abovelock rule
            for lsl in &monitor.layer_surface_layers {
                for ls in lsl.snapshot() {
                    self.render_layer(ctx, &ls.lock(), monitor, now, false, true, false);
                }
            }
            for lsl in &monitor.layer_surface_layers {
                for ls in lsl.snapshot() {
                    self.render_layer(ctx, &ls.lock(), monitor, now, true, true, false);
                }
            }
        }

        if shell_lock {
            // HyperWM: only the shell's lock-screen elements are drawn while locked (add_shell_layer filters them), in the layers' order.
            use hyperwm_embed::scene::SceneLayer;
            for layer in [
                SceneLayer::Desktop,
                SceneLayer::Panel,
                SceneLayer::Raised,
                SceneLayer::Overlay,
            ] {
                crate::embed::render::add_shell_layer(ctx, monitor, layer);
            }
        }
    }

    pub fn render_session_lock_primer(&self, ctx: &RenderContext, monitor: &MonitorSp) {
        let psessionlockxray = ConfigValue::<Integer>::new("misc:session_lock_xray");
        if psessionlockxray.get() != 0 {
            return;
        }

        let data = RectData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 1.0),
            box_: CBox::from_pos_size(Vector2D::default(), monitor.transformed_size.get()),
            ..RectData::default()
        };

        Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
    }

    /// With `RenderMode::Normal` the damage is written, otherwise it is used.
    pub fn begin_render(
        &self,
        monitor: &MonitorSp,
        damage: &mut Region,
        mode: RenderMode,
        buffer: Sp<dyn ICompositorBuffer>,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
        options: &RenderOptions,
        damage_transaction: Option<&mut Option<Transaction>>,
    ) -> bool {
        if self.context.active() {
            log!(
                Err,
                "Cannot begin rendering while a render context is active"
            );
            return false;
        }

        let resources = monitor.resources();
        let resources = resources.pin();
        let scene = if options.scene_resources.valid() {
            options.scene_resources.clone()
        } else {
            resources.scene_resources()
        };
        if !self.context.begin(scene) {
            return false;
        }

        let mut cleanup = AbortRenderGuard::new(self);

        if self.context.read_only_effects() {
            if mode == RenderMode::Normal
                || (if mode == RenderMode::FullFake {
                    !fb.valid()
                } else {
                    !buffer.valid()
                })
            {
                log!(
                    Err,
                    "Isolated scene resources require an offscreen destination"
                );
                return false;
            }
            self.init_render();
            if !resources.prepare_scene_resources(&self.context.scene_resources()) {
                return false;
            }
        }

        self.context.mode.set(mode);
        {
            let mut data = self.context.data.borrow_mut();
            data.monitor = monitor.downgrade();
            data.mouse_zoom_factor = options.mouse_zoom_factor;
            data.mouse_zoom_use_mouse = options.mouse_zoom_use_mouse;
            data.use_nearest_neighbor = options.use_nearest_neighbor;
        }

        if simple {
            let size = if fb.valid() {
                fb.framebuffer_base().size.get()
            } else {
                buffer
                    .compositor_buffer_base()
                    .texture
                    .get()
                    .texture_base()
                    .size
                    .get()
            };
            self.context.data.borrow_mut().fb_size = size;
            self.set_projection_type(&self.context, RenderProjectionType::Export);
        } else {
            self.set_projection_type(&self.context, RenderProjectionType::Monitor);
        }

        if self.context.read_only_effects() {
            let size = if simple {
                self.context.data.borrow().fb_size
            } else {
                monitor.transformed_size.get()
            };
            *damage = Region::from_box(&CBox::from_pos_size(Vector2D::default(), size));
        }

        let has_mirror_fb = resources.has_mirror_fb();

        if !self.context.read_only_effects() && has_mirror_fb && !resources.should_keep_mirror_fb()
        {
            resources.release_mirror_fb();
        }

        if self.context.mode.get() == RenderMode::FullFake {
            let started =
                self.begin_full_fake_render_internal(&self.context, monitor, damage, fb, simple);
            cleanup.done = started;
            return started;
        }

        let mut buffer_age = 0i32;

        if !buffer.valid() {
            let output = monitor.output.get();
            let swapchain = if output.valid() {
                output.output_base().swapchain.get()
            } else {
                Sp::null()
            };
            let next = if swapchain.valid() {
                swapchain.next(Some(&mut buffer_age))
            } else {
                Sp::null()
            };
            self.context.current_buffer.set(next);
            if !self.context.current_buffer.valid() {
                log!(
                    Err,
                    "Failed to acquire swapchain buffer for {}",
                    monitor.name.get()
                );
                return false;
            }
            self.context.swapchain_acquired.set(true);
        } else {
            self.context
                .current_buffer
                .set(upcast!(buffer.clone(), dyn IBuffer));
        }

        self.init_render();

        let drm_format = monitor.output.get().output_base().state.state().drm_format;
        if !self.init_render_buffer(&self.context, self.context.current_buffer.get(), drm_format) {
            log!(
                Err,
                "failed to start a render pass for output {}, no RBO could be obtained",
                monitor.name.get()
            );
            return false;
        }

        let mut transaction: Option<Transaction> = None;
        if self.context.mode.get() == RenderMode::Normal {
            let t = monitor.damage.begin_transaction();
            *damage = t.get_buffer_damage(buffer_age);
            transaction = Some(t);

            // A buffer of unknown contents (age 0: never drawn since it was allocated) is
            // repainted whole even when the damage ring has no size yet, so that no part of its
            // uninitialised memory reaches the screen.
            if buffer_age <= 0 {
                let ts = monitor.transformed_size.get();
                if ts.x > 0.0 && ts.y > 0.0 {
                    damage.add(&Region::from_box(&CBox::from_pos_size(
                        Vector2D::default(),
                        ts,
                    )));
                }
            }

            if monitor.needs_a_copy_fb() {
                damage.add(&monitor.resources().pin().pending_mirror_fb_damage());
            }
        }

        let res = self.begin_render_internal(&self.context, monitor, damage, simple);
        if !res {
            return false;
        }

        if !self.assets_initialised.get() {
            self.init_assets();
            self.assets_initialised.set(true);
        }

        if let Some(mut t) = transaction {
            match damage_transaction {
                Some(out) => *out = Some(t),
                None => t.commit(),
            }
        }

        cleanup.done = true;
        true
    }

    /// The backend's `init_render`.
    fn init_render(&self) {
        if self.has_backend() {
            self.backend.init_render(self);
        }
    }

    /// The backend's `init_render_buffer`.
    fn init_render_buffer(&self, ctx: &RenderContext, buffer: Sp<dyn IBuffer>, fmt: u32) -> bool {
        self.has_backend() && self.backend.init_render_buffer(self, ctx, buffer, fmt)
    }

    /// The backend's `begin_render_internal`.
    fn begin_render_internal(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        simple: bool,
    ) -> bool {
        self.has_backend()
            && self
                .backend
                .begin_render_internal(self, ctx, monitor, damage, simple)
    }

    /// The backend's `begin_full_fake_render_internal`.
    fn begin_full_fake_render_internal(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
        simple: bool,
    ) -> bool {
        self.has_backend()
            && self
                .backend
                .begin_full_fake_render_internal(self, ctx, monitor, damage, fb, simple)
    }

    pub fn start_render_pass(&self, ctx: &RenderContext) {
        if self.has_backend() {
            self.backend.start_render_pass(self, ctx)
        }
    }

    pub fn end_render(&self, rendering_done_callback: Option<Box<dyn FnOnce()>>) -> RenderResult {
        if !self.has_backend() {
            // A renderer without a backend has nothing to submit; the session ends as an aborted one.
            self.abort_render();
            return RenderResult::default();
        }
        self.backend.end_render(self, rendering_done_callback)
    }

    pub fn abort_render(&self) {
        if self.has_backend() {
            self.backend.abort_render(self)
        } else {
            renderer_abort_render_base(self)
        }
    }

    pub fn finish_render(&self) {
        let rb = self.context.current_renderbuffer.get();
        if rb.valid() {
            rb.unbind();
        }
        drop(rb);
        self.context.reset();
    }

    /// Sets the damage.
    pub fn set_damage(&self, ctx: &RenderContext, damage: &Region, final_damage: Option<Region>) {
        let mut data = ctx.data.borrow_mut();
        data.damage.set(damage);
        let final_damage = final_damage.unwrap_or_else(|| damage.copy());
        data.final_damage.set(&final_damage);
    }

    pub fn set_projection_type_size(&self, ctx: &RenderContext, fb_size: &Vector2D) {
        ctx.data.borrow_mut().fb_size = *fb_size;
        self.set_projection_type(ctx, RenderProjectionType::Fb);
    }

    /// Sets the projection type.
    pub fn set_projection_type(&self, ctx: &RenderContext, projection_type: RenderProjectionType) {
        let (monitor, fb_size) = {
            let mut data = ctx.data.borrow_mut();
            data.projection_type = projection_type;
            (data.monitor.clone(), data.fb_size)
        };
        let projection = match projection_type {
            RenderProjectionType::Monitor | RenderProjectionType::Export => Mat3x3::identity(),
            RenderProjectionType::Output => monitor.pin().get_transform_matrix(),
            RenderProjectionType::Fb => get_fb_projection(&monitor, &fb_size),
        };
        ctx.data.borrow_mut().target_projection = projection;
    }

    /// Returns the box projection.
    pub fn get_box_projection(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        transform: Option<Transform>,
    ) -> Mat3x3 {
        ctx.data.borrow().target_projection.project_box(
            box_,
            transform.unwrap_or(Transform::Normal),
            box_.rot as f32,
        )
    }

    pub fn project_box_to_target(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        transform: Option<Transform>,
    ) -> Mat3x3 {
        let (projection_type, monitor, fb_size) = {
            let data = ctx.data.borrow();
            (data.projection_type, data.monitor.clone(), data.fb_size)
        };
        let target_size = if projection_type == RenderProjectionType::Monitor {
            monitor.pin().transformed_size.get()
        } else {
            fb_size
        };
        let output_projection = if projection_type == RenderProjectionType::Output {
            monitor.pin().get_scale_matrix()
        } else {
            Mat3x3::output_projection(&target_size, Transform::Normal)
        };

        let mut m = output_projection.copy();
        m.multiply(&self.get_box_projection(ctx, box_, transform));
        m
    }

    pub fn blur_main_framebuffer(
        &self,
        ctx: &RenderContext,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<dyn IFramebuffer> {
        let render_target = ctx.data.borrow().current_fb.clone();
        let last_capture = ctx
            .backdrop_captures
            .with(|c| c.last().map(|c| c.framebuffer.clone()));
        let blur_source = match last_capture {
            Some(fb) if fb.valid() => fb,
            _ => render_target.clone(),
        };

        if !blur_source.valid() || !blur_source.get_texture().valid() {
            log!(
                Err,
                "BUG THIS: null fb texture while attempting to blur main fb?! (introspection off?!)"
            );
            let resources = ctx.scene_resources();
            if resources.valid() {
                return if resources.blur_texture().valid() {
                    resources.blur_framebuffer()
                } else {
                    Sp::null()
                };
            }
            return ctx
                .data
                .borrow()
                .monitor
                .pin()
                .resources()
                .pin()
                .blur_fb
                .clone();
        }

        let _guard = self.bind_temp_fb(ctx, render_target); // blurFramebuffer messes with FB bindings
        self.blur_framebuffer(ctx, blur_source, strength, original_damage, context)
    }

    pub fn begin_backdrop_scope(&self, ctx: &RenderContext, scope: Sp<BackdropScope>) {
        rassert!(scope.valid(), "Cannot begin a null backdrop scope");

        let mut backdrop: Sp<dyn IFramebuffer> = Sp::null();
        let current_fb = ctx.data.borrow().current_fb.clone();
        if scope.required.get()
            && !scope.damage.borrow().empty()
            && current_fb.valid()
            && current_fb.get_texture().valid()
        {
            backdrop = self.get_work_buffer(ctx, None);
            if backdrop.valid() {
                let render_target = current_fb.clone();
                let saved_blend = crate::render::vulkan::G_VULKAN
                    .try_pin()
                    .is_some_and(|vk| vk.blend_enabled());

                let _state = ctx.save_draw_state();
                let _restore_bindings = BindingGuard::new(self, ctx, render_target.clone());
                let _restore_blend = BlendGuard {
                    renderer: self,
                    saved: saved_blend,
                };
                self.bind_fb(ctx, backdrop.clone());

                let mut copy_damage = scope.damage.borrow().copy();
                self.expand_blur_damage(&mut copy_damage, 1.0);
                let ts = ctx.data.borrow().monitor.pin().transformed_size.get();
                copy_damage.intersect(&Region::from_box(&CBox::from_pos_size(
                    Vector2D::default(),
                    ts,
                )));

                {
                    let mut data = ctx.data.borrow_mut();
                    data.damage = copy_damage;
                    data.render_modif = RenderModifData::default();
                    data.use_nearest_neighbor = true;
                }
                self.blend(false);
                self.render_off_to_main(ctx, render_target);
            } else {
                thread_local! {
                    static WARNED: Cell<bool> = const { Cell::new(false) };
                }
                if !WARNED.with(|w| w.replace(true)) {
                    log!(
                        Warn,
                        "Failed to allocate a clean backdrop buffer; live blur will include the current window's rendered content"
                    );
                }
            }
        }

        ctx.backdrop_captures.push(BackdropCapture {
            scope,
            framebuffer: backdrop,
        });
    }

    pub fn end_backdrop_scope(&self, ctx: &RenderContext, scope: Sp<BackdropScope>) {
        let balanced = ctx
            .backdrop_captures
            .with(|c| c.last().is_some_and(|last| last.scope == scope));
        rassert!(balanced, "Unbalanced runtime backdrop scope");
        let popped = ctx.backdrop_captures.pop();
        drop(popped);
    }

    pub fn blur_framebuffer(
        &self,
        ctx: &RenderContext,
        source: Sp<dyn IFramebuffer>,
        strength: f32,
        original_damage: &Region,
        context: &BlurContext,
    ) -> Sp<dyn IFramebuffer> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend
            .blur_framebuffer(self, ctx, source, strength, original_damage, context)
    }

    pub fn render_off_to_main(&self, ctx: &RenderContext, off: Sp<dyn IFramebuffer>) {
        if self.has_backend() {
            self.backend.render_off_to_main(self, ctx, off);
        }
    }

    pub fn schedule_frame_for_animated_blur(
        &self,
        ctx: &RenderContext,
        damage: &Region,
        uses_precomputed_blur: bool,
    ) {
        let monitor = ctx.data.borrow().monitor.clone();
        let Some(monitor) = monitor.try_pin() else {
            return;
        };
        if ctx.read_only_effects()
            || ctx.mode.get() != RenderMode::Normal
            || monitor.is_mirror()
            || damage.empty()
        {
            return;
        }

        if uses_precomputed_blur {
            monitor.blur_fb_dirty.set(true);
        }

        monitor.add_damage_region(damage);
    }

    pub fn pre_blur_for_current_monitor(&self, ctx: &RenderContext, fake_damage: &Region) {
        let blurred_fb = self.blur_main_framebuffer(ctx, 1.0, fake_damage, &BlurContext::default());
        let blurred_tex = if blurred_fb.valid() {
            blurred_fb.get_texture()
        } else {
            Sp::null()
        };
        let resources = ctx.scene_resources();
        let destination = if resources.valid() {
            resources.blur_framebuffer()
        } else {
            ctx.data
                .borrow()
                .monitor
                .pin()
                .resources()
                .pin()
                .blur_fb
                .clone()
        };
        if !blurred_tex.valid() || !destination.valid() || !destination.is_allocated() {
            return;
        }

        // render onto blurFB
        {
            let _guard = self.bind_temp_fb(ctx, destination);

            self.draw_clear(
                ctx,
                &ClearData {
                    color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                },
                &Region::default(),
            );

            let ts = ctx.data.borrow().monitor.pin().transformed_size.get();
            self.draw_tex(
                ctx,
                &TexRenderData {
                    tex: blurred_tex,
                    box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                    damage: fake_damage.copy(),
                    ..TexRenderData::default()
                },
                fake_damage,
            ); // .noAA = true
        }

        if resources.valid() {
            resources.complete_pre_blur();
        } else {
            let monitor = ctx.data.borrow().monitor.pin();
            monitor.blur_fb_dirty.set(false);
            monitor.blur_fb_should_render.set(false);
        }
    }

    pub fn clear_cm_settings_cache(&self, ctx: &RenderContext) {
        ctx.cm_settings_cache.clear();
    }

    /// HyperWM (docs/PICTURE.md, section 11): the content peak (cd/m²) the
    /// tone mapping assumes for a source described by `desc`.
    ///
    /// For PQ and HLG: `max_cll` if the client set it, else the mastering
    /// display's maximum luminance if set, else the client's `luminances.max`
    /// as given (clients that pass their real peak there keep a 1:1
    /// picture), else the transfer function's default. The Windows built-ins
    /// (`windows_builtin`: scRGB and BT2100 of the colour-management
    /// protocol) carry no peak of their own, so they skip `luminances.max`
    /// and scRGB takes PQ's 10000 cd/m². Any other source keeps upstream's
    /// rule: `luminances.max`, else the reference luminance.
    pub fn tonemap_content_peak(
        desc: &crate::helpers::cm::color_management::ImageDescriptionData,
        windows_builtin: bool,
    ) -> f32 {
        use crate::helpers::cm::color_management::HDR_MAX_LUMINANCE;
        let hdr_transfer = matches!(
            desc.transfer_function,
            TransferFunction::St2084Pq | TransferFunction::Hlg
        );
        if !hdr_transfer && !windows_builtin {
            return if desc.luminances.max > 0 {
                desc.luminances.max as f32
            } else {
                desc.luminances.reference as f32
            };
        }
        if desc.max_cll > 0 {
            desc.max_cll as f32
        } else if desc.mastering_luminances.max > 0 {
            desc.mastering_luminances.max as f32
        } else if !windows_builtin && desc.luminances.max > 0 {
            desc.luminances.max as f32
        } else if hdr_transfer {
            desc.get_tf_max_luminance(-1)
        } else {
            HDR_MAX_LUMINANCE
        }
    }

    /// HyperWM (docs/PICTURE.md, section 11): the display peak an HLG source
    /// is rendered for, the peak of its OOTF (BT.2100): the target's peak,
    /// at least 400 cd/m² (the lower end of BT.2100's gamma formula), at most
    /// the content peak.
    pub fn hlg_display_peak(content_peak: f32, target_peak: f32) -> f32 {
        target_peak.max(400.0).min(content_peak)
    }

    /// HyperWM (docs/PICTURE.md, section 11): the reference luminance of an
    /// HLG source rendered for `display_peak` over `[black, display_peak]`:
    /// the display light of HLG's reference white (the signal 0.75 after the
    /// OOTF, about 203 cd/m² at 1000 cd/m²), scaled by the client's
    /// `nominal_reference` relative to 203 cd/m². On a dimmer display the
    /// reference white is darker, so mapping it onto an SDR target's white
    /// keeps HLG as bright as SDR content.
    pub fn hlg_reference_luminance(display_peak: f32, black: f32, nominal_reference: f32) -> f32 {
        use hyperwm_vulkan::cm::{hlg_ootf, tf_inv_hlg};
        let peak = f64::from(display_peak);
        let display = hlg_ootf(tf_inv_hlg([0.75; 3]), peak)[1];
        let white = display * (peak - f64::from(black)) + f64::from(black);
        (white * f64::from(nominal_reference) / 203.0) as f32
    }

    /// HyperWM (docs/PICTURE.md, section 11): the tone-mapping mode of a
    /// draw: the window rule `tonemap` when one set it, else
    /// `render:cm_tonemap` (the default for windows without the rule and for
    /// every surface that is not a window, the shell's layers included).
    pub fn effective_tonemap_mode(rule: Option<i64>, default_mode: i64) -> i32 {
        rule.unwrap_or(default_mode) as i32
    }

    /// Returns the cm settings.
    pub fn get_cm_settings(
        &self,
        ctx: &RenderContext,
        image_description: PImageDescription,
        target_image_description: PImageDescription,
        surface: Sp<WlSurfaceResource>,
        modify_sdr: bool,
        sdr_min_luminance: f32,
        sdr_max_luminance: i32,
        should_use_surface: bool,
    ) -> CmSettings {
        use crate::helpers::transfer_function::{Tf, from_config};

        let _ = surface;
        let src = image_description.pin();
        let dst = target_image_description.pin();
        let src_id = src.id();
        let dst_id = dst.id();
        let (data_surface, current_window, monitor) = {
            let data = ctx.data.borrow();
            (
                data.surface.clone(),
                data.current_window.clone(),
                data.monitor.clone(),
            )
        };
        let s_ptr = if should_use_surface {
            data_surface.addr()
        } else {
            0
        };

        let cached = ctx.cm_settings_cache.with(|cache| {
            cache
                .iter()
                .find(|entry| {
                    entry.src_desc_id == src_id
                        && entry.dst_desc_id == dst_id
                        && entry.surface_ptr == s_ptr
                        && entry.modify_sdr == modify_sdr
                        && entry.sdr_min_luminance == sdr_min_luminance
                        && entry.sdr_max_luminance == sdr_max_luminance
                })
                .map(|entry| entry.settings)
        });
        if let Some(settings) = cached {
            return settings;
        }

        let sdr_eotf = from_config(false);

        let default_tonemap_mode = ConfigValue::<Integer>::new("render:cm_tonemap").get();
        let tonemap_rule = if should_use_surface && let Some(w) = current_window.try_pin() {
            let rule = w.rule_applicator.tonemap();
            let rule = rule.borrow();
            rule.has_value().then(|| rule.value())
        } else {
            None
        };
        let tonemap_mode = Self::effective_tonemap_mode(tonemap_rule, default_tonemap_mode);

        let src_value = src.value();
        let dst_value = dst.value();
        let src_tf = if should_use_surface
            && data_surface.valid()
            && (src_value.transfer_function == TransferFunction::Gamma22
                || src_value.transfer_function == TransferFunction::Srgb)
        {
            let has_cm = data_surface.pin().color_management.get().valid();
            if has_cm {
                if sdr_eotf == Tf::ForcedGamma22
                    && src_value.transfer_function == TransferFunction::Srgb
                {
                    TransferFunction::Gamma22
                } else {
                    src_value.transfer_function
                }
            } else if sdr_eotf == Tf::Srgb {
                TransferFunction::Srgb
            } else if sdr_eotf == Tf::Gamma22 || sdr_eotf == Tf::ForcedGamma22 {
                TransferFunction::Gamma22
            } else {
                src_value.transfer_function
            }
        } else {
            src_value.transfer_function
        };

        let needs_sdr_mod = modify_sdr && is_sdr2hdr(ctx, src_value, dst_value);
        let dst_max_luminance = if dst_value.luminances.max > 0 {
            dst_value.luminances.max as f32
        } else {
            10000.0
        };
        // HyperWM: the content peak replaces upstream's luminances.max (and the transfer function's maximum for HDR
        // to SDR); an HLG source is rendered for the target's peak (its OOTF in the shader reads the top of the
        // source range).
        let windows_builtin = {
            use crate::helpers::cm::color_management::{
                bt2100_image_description, scrgb_image_description,
            };
            src_id == scrgb_image_description().pin().id()
                || src_id == bt2100_image_description().pin().id()
        };
        let content_peak = Self::tonemap_content_peak(src_value, windows_builtin);
        let hlg_peak = (src_value.transfer_function == TransferFunction::Hlg)
            .then(|| Self::hlg_display_peak(content_peak, dst_max_luminance));
        let max_luminance = hlg_peak.unwrap_or(content_peak);
        let src_ref_luminance = match hlg_peak {
            Some(peak) => Self::hlg_reference_luminance(
                peak,
                src_value.get_tf_min_luminance(-1.0),
                src_value.luminances.reference as f32,
            ),
            None => src_value.luminances.reference as f32,
        };

        let matrix = src
            .get_primaries()
            .pin()
            .convert_matrix(&dst.get_primaries());
        let to_xyz = *dst.get_primaries().pin().to_xyz();

        let (sdr_saturation, sdr_brightness) = match monitor.try_pin() {
            Some(m) => (m.sdr_saturation.get(), m.sdr_brightness.get()),
            None => (0.0, 0.0),
        };
        let needs_mod = needs_sdr_mod
            && ((sdr_saturation > 0.0 && sdr_saturation != 1.0)
                || (sdr_brightness > 0.0 && sdr_brightness != 1.0));

        let needs_tonemap = max_luminance >= dst_max_luminance * 1.01;

        let result = CmSettings {
            source_tf: src_tf,
            target_tf: dst_value.transfer_function,
            src_tf_range: TfRange {
                min: src_value.get_tf_min_luminance(if needs_sdr_mod {
                    sdr_min_luminance
                } else {
                    -1.0
                }),
                max: hlg_peak.unwrap_or_else(|| {
                    src_value.get_tf_max_luminance(if needs_sdr_mod {
                        sdr_max_luminance
                    } else {
                        -1
                    })
                }),
            },
            dst_tf_range: TfRange {
                min: dst_value.get_tf_min_luminance(if needs_sdr_mod {
                    sdr_min_luminance
                } else {
                    -1.0
                }),
                max: dst_value.get_tf_max_luminance(if needs_sdr_mod {
                    sdr_max_luminance
                } else {
                    -1
                }),
            },
            src_ref_luminance,
            dst_ref_luminance: dst_value.luminances.reference as f32,
            convert_matrix: *matrix.mat(),

            needs_tonemap: tonemap_mode != 0 && needs_tonemap,
            tonemap_mode,
            max_luminance: if needs_tonemap && tonemap_mode == 2 {
                dst_max_luminance
            } else {
                max_luminance * dst_value.luminances.reference as f32 / src_ref_luminance
            },
            dst_max_luminance,
            dst_primaries2_xyz: *to_xyz.mat(),
            needs_sdr_mod: needs_mod,
            sdr_saturation: if needs_sdr_mod && sdr_saturation > 0.0 {
                sdr_saturation
            } else {
                1.0
            },
            sdr_brightness_multiplier: if needs_sdr_mod && sdr_brightness > 0.0 {
                sdr_brightness
            } else {
                1.0
            },
        };

        ctx.cm_settings_cache.push(CmSettingsCacheEntry {
            src_desc_id: src_id,
            dst_desc_id: dst_id,
            surface_ptr: s_ptr,
            modify_sdr,
            sdr_min_luminance,
            sdr_max_luminance,
            settings: result,
        });

        result
    }

    /// Where `monitor` shows the picture of the output it mirrors: scaled to fit, centred.
    fn mirrored_picture_box(mts: Vector2D, rts: Vector2D) -> CBox {
        let scale = (mts.x / rts.x).min(mts.y / rts.y);
        let mut monbox = CBox::new(0.0, 0.0, rts.x * scale, rts.y * scale);

        monbox.x = (mts.x - monbox.w) / 2.0;
        monbox.y = (mts.y - monbox.h) / 2.0;
        monbox
    }

    /// Adds the software cursor of the mirrored output to the pass of `monitor`.
    fn render_mirrored_cursor(&self, monitor: &MonitorSp) {
        let mirrored = monitor.mirror_of.get().lock();
        if !mirrored.valid() || !self.should_render_cursor() {
            return;
        }
        let picture_box = Self::mirrored_picture_box(
            monitor.transformed_size.get(),
            mirrored.transformed_size.get(),
        );
        crate::pointer::pointer_manager::mgr()
            .pin()
            .render_mirrored_software_cursor(mirrored, &picture_box);
    }

    pub fn render_mirrored(&self, ctx: &RenderContext) {
        let monitor = ctx.data.borrow().monitor.pin();
        let mirrored = monitor.mirror_of.get().pin();

        // saveBufferForMirror should create it
        let mirrored_resources = mirrored.resources();
        if !mirrored_resources.pin().has_mirror_fb() {
            return;
        }

        let monbox = Self::mirrored_picture_box(
            monitor.transformed_size.get(),
            mirrored.transformed_size.get(),
        );

        let mirror_tex = mirrored_resources.pin().get_mirror_texture();

        Self::add_pass_element(
            ctx,
            Self::element(ClearPassElement::new(ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            })),
        );

        let data = TexRenderData {
            tex: mirror_tex,
            box_: monbox,
            ..TexRenderData::default()
        };

        Self::add_pass_element(ctx, Self::element(TexPassElement::new(data)));
    }

    /// Emits the render stage event on the event bus (`context` says whether
    /// the renderer's context is live).
    fn emit_stage(&self, stage: RenderStage, monitor: &MonitorSp, context: bool) {
        crate::event::event_bus::bus().events.render.stage.emit(
            crate::event::event_bus::RenderStageEvent {
                stage,
                monitor: monitor.clone(),
                context,
            },
        );
    }

    pub fn render_monitor(&self, monitor: &MonitorSp) {
        self.render_monitor_full(monitor, true);
    }

    /// With the second parameter.
    pub fn render_monitor_full(&self, monitor: &MonitorSp, commit: bool) {
        use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
        use hyperwm_backend::output::output::{OutputPresentationMode, ScheduleFrameReason};

        if self.rendering_monitor.get() || self.context.active() || !monitor.valid() {
            return;
        }

        // A renderer without a backend draws nothing (see the notes at the top of the file).
        if !self.has_backend() {
            return;
        }

        // Hooks outside a render session must not re-enter monitor orchestration.
        self.rendering_monitor.set(true);
        struct MonitorRenderGuard<'a>(&'a Cell<bool>);
        impl Drop for MonitorRenderGuard<'_> {
            fn drop(&mut self) {
                self.0.set(false);
            }
        }
        let _monitor_render_guard = MonitorRenderGuard(&self.rendering_monitor);

        let pdebugoverlay = ConfigValue::<Integer>::new("debug:overlay");
        let pdamagetrackingmode = ConfigValue::<Integer>::new("debug:damage_tracking");
        let pdamageblink = ConfigValue::<Integer>::new("debug:damage_blink");
        let psoldamage = ConfigValue::<Integer>::new("debug:render_solitary_wo_damage");
        let pvfr = ConfigValue::<Integer>::new("debug:vfr");

        let mut statics = self.statics.get();

        let zoomfactor = monitor.cursor_zoom.pin().value();

        let pixel_size = monitor.pixel_size.get();
        if pixel_size.x < 1.0 || pixel_size.y < 1.0 {
            log!(
                Err,
                "Refusing to render a monitor because of an invalid pixel size: {}",
                pixel_size
            );
            return;
        }

        if pdamageblink.get() == 0 {
            statics.damage_blink_cleanup = 0;
        }

        if pdebugoverlay.get() == 1 {
            statics.render_start = steady_now();
        }
        self.statics.set(statics);

        let session_active = crate::compositor::G_COMPOSITOR
            .try_pin()
            .is_some_and(|c| c.session_active.get());
        if !session_active {
            return;
        }

        crate::event::event_bus::bus()
            .events
            .render
            .pre_checks
            .emit(monitor.clone());

        if let Some(animations) = crate::animation::animation_manager::mgr().try_pin() {
            animations.frame_tick();
        }

        {
            let mut statics = self.statics.get();
            if !statics.start_emitted {
                statics.start_emitted = true;
                self.statics.set(statics);
                crate::event::event_bus::bus().events.start.emit(());
            }
        }

        if monitor.scheduled_recalc.get() {
            monitor.scheduled_recalc.set(false);
            let active = monitor.active_workspace.get();
            if active.valid() {
                // might be missing (mirror)
                active
                    .space()
                    .recalculate(crate::layout::space::space::RecalculateReason::RenderMonitor);
            }
        }

        // the needs-frame flag can be cleared by commits that didnt consume our damage like a
        // commit while a pageflip was in flight, so pending damage must keep the frame alive.
        // HyperWM: so can a frame the embedded shell asked for during the last frame; its
        // request is kept until its render is called (docs/PICTURE.md section 4.8).
        let output = monitor.output.get();
        if !output.output_base().needs_frame.get()
            && monitor.force_full_frames.get() == 0
            && !monitor.damage.has_changed()
            && !crate::embed::render::shell_wants_frame(monitor)
        {
            return;
        }

        if !monitor.commit_coordinator.can_begin_frame() {
            monitor.pending_frame.set(true);
            return;
        }

        if pdebugoverlay.get() == 1 {
            seams::debug_overlay_frame_data(monitor);
        }

        // HyperWM: the embedded shell renders its frame first (docs/PICTURE.md section 4.8); it says whether damage follows.
        if crate::embed::render::begin_output_frame(&self.context, monitor) {
            self.damage_monitor(monitor);
        }

        // tearing and DS first
        let should_tear = monitor.update_tearing();
        let can_attempt_direct_scanout = monitor.can_attempt_direct_scanout_fast();
        let presentation_mode = if should_tear {
            OutputPresentationMode::Immediate
        } else {
            OutputPresentationMode::Vsync
        };
        if output.output_base().state.state().presentation_mode != presentation_mode {
            output
                .output_base()
                .state
                .set_presentation_mode(presentation_mode);
        }

        if can_attempt_direct_scanout {
            self.handle_fullscreen_settings(monitor);
            if monitor.attempt_direct_scanout() {
                crate::embed::render::end_output_frame(&self.context, monitor);
                return;
            } else if !monitor.last_scanout.get().expired()
                || monitor.direct_scanout_is_active.get()
            {
                monitor.handle_ds_leave();
            }
        }

        crate::event::event_bus::bus()
            .events
            .render
            .pre
            .emit(monitor.clone());

        let now = steady_now();

        if !self.should_render_monitor(monitor) && self.statics.get().damage_blink_cleanup == 0 {
            crate::embed::render::end_output_frame(&self.context, monitor);
            return;
        }

        if pdamagetrackingmode.get() == -1 {
            log!(Crit, "Damage tracking mode -1 ????");
            crate::embed::render::end_output_frame(&self.context, monitor);
            return;
        }

        self.emit_stage(RenderStage::Pre, monitor, false);

        monitor.rendering_active.set(true);
        struct RenderingGuard<'a>(&'a Renderer, MonitorSp);
        impl Drop for RenderingGuard<'_> {
            fn drop(&mut self) {
                self.1.rendering_active.set(false);
                crate::embed::render::end_output_frame(&self.0.context, &self.1);
            }
        }
        let _rendering_guard = RenderingGuard(self, monitor.clone());

        // Most frames have no fading-out windows or layers for this monitor.
        let fading = crate::desktop::state::fading_out_state::fading_out_state();
        if !fading.fadeouts().is_empty() {
            fading.cleanup_for_monitor(monitor);
        }

        // TODO: this is getting called with extents being 0,0,0,0 should it be?
        // potentially can save on resources.

        let mut statics = self.statics.get();
        if statics.zoom_lock && zoomfactor == 1.0 {
            crate::pointer::pointer_manager::mgr()
                .pin()
                .unlock_software_all();
            statics.zoom_lock = false;
        } else if !statics.zoom_lock && zoomfactor != 1.0 {
            crate::pointer::pointer_manager::mgr()
                .pin()
                .lock_software_all();
            statics.zoom_lock = true;
        }
        self.statics.set(statics);

        let mut render_options = RenderOptions::default();
        let pointer_monitor = crate::state::monitor_state::monitor_state()
            .query()
            .vec(
                crate::pointer::pointer_manager::mgr()
                    .pin()
                    .untransformed_position(),
            )
            .run();
        let zoom_progress = monitor.zoom_anim_progress.pin().value();
        render_options.mouse_zoom_factor =
            crate::output::monitor_zoom_controller::MonitorZoomController::zoom_factor(
                zoomfactor,
                zoom_progress,
                *monitor == pointer_monitor,
            );

        if zoom_progress != 1.0 {
            render_options.mouse_zoom_use_mouse = false;
            render_options.use_nearest_neighbor = false;
        }

        let zoom_damage_entire = monitor
            .zoom_controller
            .should_damage_entire(render_options.mouse_zoom_factor);

        let mut damage = Region::default();
        let mut damage_transaction: Option<Transaction> = None;
        if !self.begin_render(
            monitor,
            &mut damage,
            RenderMode::Normal,
            Sp::null(),
            Sp::null(),
            false,
            &render_options,
            Some(&mut damage_transaction),
        ) {
            log!(Err, "renderer: couldn't begin_render()!");
            return;
        }
        let mut cleanup = AbortRenderGuard::new(self);

        let ts = monitor.transformed_size.get();
        // if we have no tracking or full tracking, invalidate the entire monitor
        if pdamagetrackingmode.get() == DamageTrackingModes::None as i64
            || pdamagetrackingmode.get() == DamageTrackingModes::Monitor as i64
            || monitor.force_full_frames.get() > 0
            || self.statics.get().damage_blink_cleanup > 0
            || zoom_damage_entire
        {
            damage = Region::from_box(&CBox::new(
                0.0,
                0.0,
                ((ts.x as i32) * 10) as f64,
                ((ts.y as i32) * 10) as f64,
            ));
        }

        let final_damage = damage.copy();

        let ctx = &self.context;
        // update damage in renderdata as we modified it
        self.set_damage(ctx, &damage, Some(final_damage.copy()));

        if monitor.force_full_frames.get() > 0 {
            monitor
                .force_full_frames
                .set(monitor.force_full_frames.get() - 1);
            if monitor.force_full_frames.get() > 10 {
                monitor.force_full_frames.set(0);
            }
        }

        self.emit_stage(RenderStage::Begin, monitor, true);

        let mut render_cursor = true;

        let solitary = monitor.solitary_client.get().lock();
        if solitary.valid() && (!final_damage.empty() || psoldamage.get() != 0) {
            self.render_window(
                ctx,
                &solitary,
                monitor,
                &solitary.presentation().render_presentation(),
                &now,
                false,
                RenderPassMode::Main, /* solitary = no popups */
                false,
                false,
            );
        } else if !final_damage.empty() {
            let is_mirror = monitor.is_mirror();
            let scene = MonitorScene::new(monitor.downgrade());
            scene.draw(ctx, &now);

            if is_mirror {
                render_cursor = false;
                // the mirror copy holds no cursor: this output draws the mirrored one
                self.render_mirrored_cursor(monitor);
            } else {
                if *monitor == crate::desktop::state::focus_state::focus_state().monitor() {
                    seams::notification_overlay_draw(ctx, monitor);
                    seams::error_overlay_draw(ctx);
                }

                // for drawing the debug overlay
                let monitors = crate::state::monitor_state::monitor_state().monitors();
                if !monitors.is_empty() && *monitor == monitors[0] && pdebugoverlay.get() == 1 {
                    let mut statics = self.statics.get();
                    statics.render_start_overlay = steady_now();
                    self.statics.set(statics);
                    seams::debug_overlay_draw(ctx);
                    let mut statics = self.statics.get();
                    statics.end_render_overlay = steady_now();
                    self.statics.set(statics);
                }

                let mut statics = self.statics.get();
                if pdamageblink.get() != 0 && statics.damage_blink_cleanup == 0 {
                    let data = RectData {
                        box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                        color: ColorRgba::new(1.0, 0.0, 1.0, (100.0 / 255.0) as f32),
                        ..RectData::default()
                    };
                    ctx.pass.add(Self::element(RectPassElement::new(data)));
                    statics.damage_blink_cleanup = 1;
                } else if pdamageblink.get() != 0 {
                    statics.damage_blink_cleanup += 1;
                    if statics.damage_blink_cleanup > 3 {
                        statics.damage_blink_cleanup = 0;
                    }
                }
                self.statics.set(statics);
            }
        } else if !monitor.is_mirror() {
            let active = monitor.active_workspace.get();
            if active.valid() {
                self.send_frame_events_to_workspace(monitor, &active, &now);
            }
            let special = monitor.active_special_workspace.get();
            if special.valid() {
                self.send_frame_events_to_workspace(monitor, &special, &now);
            }
        }

        render_cursor = render_cursor && self.should_render_cursor();

        if render_cursor {
            let mut damage = ctx.data.borrow().damage.copy();
            crate::pointer::pointer_manager::mgr()
                .pin()
                .render_software_cursors_for(
                    monitor.self_.get().lock(),
                    &now,
                    &mut damage,
                    None,
                    false,
                    false,
                );
        }

        let dpms_black = monitor.dpms_black_opacity.pin().value();
        if dpms_black != 0.0 {
            // render the DPMS black if we are animating
            let data = RectData {
                box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                color: crate::helpers::color::colors::BLACK.modify_a(dpms_black),
                ..RectData::default()
            };
            ctx.pass.add(Self::element(RectPassElement::new(data)));
        }

        self.emit_stage(RenderStage::LastMoment, monitor, true);

        cleanup.done = true;
        let render_result = self.end_render(None);

        let mut frame_damage = render_result.final_damage.copy();

        let transform = crate::helpers::math::math::invert_transform_wl(monitor.transform.get());
        frame_damage.transform(
            crate::helpers::math::math::transform_from_wl(transform),
            ts.x,
            ts.y,
        );

        if pdamagetrackingmode.get() == DamageTrackingModes::None as i64
            || pdamagetrackingmode.get() == DamageTrackingModes::Monitor as i64
        {
            frame_damage.add_rect(0.0, 0.0, (ts.x as i32) as f64, (ts.y as i32) as f64);
        }

        if pdamageblink.get() != 0 {
            frame_damage.add(&damage);
        }

        self.emit_stage(RenderStage::Post, monitor, false);

        output.output_base().state.add_damage(&frame_damage);
        let submitted = if commit {
            self.commit_pending_and_do_explicit_sync_full(
                monitor,
                damage_transaction.take(),
                &render_result.final_damage,
            )
        } else {
            if let Some(mut t) = damage_transaction.take() {
                t.commit();
            }
            monitor
                .commit_coordinator
                .stage_rendered_damage(&render_result.final_damage, monitor.needs_a_copy_fb());
            true
        };

        if should_tear && submitted {
            monitor.tearing_state.borrow_mut().busy = true;
        }

        if pdamageblink.get() != 0 || pvfr.get() == 0 || monitor.pending_frame.get() {
            monitor.schedule_frame_reason(ScheduleFrameReason::RenderMonitor);
        }

        monitor.pending_frame.set(false);

        if pdebugoverlay.get() == 1 {
            let statics = self.statics.get();
            let duration_us =
                (steady_now().saturating_sub(statics.render_start)).as_nanos() as f32 / 1000.0;
            seams::debug_overlay_render_data(monitor, duration_us);

            let monitors = crate::state::monitor_state::monitor_state().monitors();
            if !monitors.is_empty() && *monitor == monitors[0] {
                let overlay_us = (statics
                    .end_render_overlay
                    .saturating_sub(statics.render_start_overlay))
                .as_nanos() as f32
                    / 1000.0;
                let no_overlay_us = duration_us - overlay_us;
                seams::debug_overlay_render_data_no_overlay(monitor, no_overlay_us);
            } else {
                seams::debug_overlay_render_data_no_overlay(monitor, duration_us);
            }
        }
    }

    /// The colour management and HDR of a monitor for its fullscreen window.
    pub fn handle_fullscreen_settings(&self, monitor: &MonitorSp) {
        use crate::helpers::cm_type::CmType;
        use crate::managers::fullscreen::fullscreen_controller::controller as fs;
        use crate::protocols::types::content_type::{ContentType, to_drm};

        let pct = ConfigValue::<Integer>::new("render:send_content_type");
        let pautohdr = ConfigValue::<Integer>::new("render:cm_auto_hdr");
        let pnonshader = ConfigValue::<Integer>::new("render:non_shader_cm");
        let pnsinterop = ConfigValue::<Integer>::new("render:non_shader_cm_interop");

        let configured_hdr =
            monitor.cm_type.get() == CmType::HdrEdid || monitor.cm_type.get() == CmType::Hdr;
        let mut want_hdr = configured_hdr;

        let fullscreen_window = fs().get_fullscreen_window_monitor(monitor, true);
        let output = monitor.output.get();
        let state = output.output_base().state.clone();
        // HyperWM: the embedded shell is told of new HDR metadata
        // (`OutputInfo::hdr`) once it is in the output state.
        let mut hdr_metadata_set = false;

        if monitor.supports_hdr() {
            // HDR metadata determined by
            // HDR scRGB - monitor settings
            // HDR PQ surface & DS is active - surface settings

            let mut hdr_is_handled = false;
            if fullscreen_window.valid() {
                let root_surf = fullscreen_window.wl_surface().resource();
                let surf = root_surf.find_with_cm();

                // we have a surface with image description
                let cm = if surf.valid() {
                    surf.color_management.get()
                } else {
                    Wp::null()
                };
                if let Some(cm) = cm.try_pin()
                    && cm.has_image_description()
                {
                    let surface_is_hdr = cm.is_hdr();
                    want_hdr = pautohdr.get() != 0 && surface_is_hdr;
                    if fullscreen_window
                        .rule_applicator
                        .no_auto_hdr()
                        .borrow()
                        .value_or_default()
                    {
                        want_hdr = configured_hdr;
                    }
                    // HyperWM: only a PQ surface drives the metadata while it is
                    // scanned out directly; for HLG `create_hdr_metadata` has no
                    // infoframe (it would put the output in SDR), so the
                    // monitor's metadata stays (docs/PICTURE.md).
                    if surface_is_hdr
                        && !cm.is_windows_sc_rgb()
                        && cm.image_description().transfer_function == TransferFunction::St2084Pq
                        && !monitor.last_scanout.get().expired()
                    {
                        // DS HDR
                        let needs_hdr_metadata_update = cm.needs_hdr_metadata_update()
                            || monitor.previous_fs_window.get() != fullscreen_window.downgrade()
                            || monitor.needs_hdr_update.get();
                        if cm.needs_hdr_metadata_update() {
                            log!(Info, "[CM] Recreating HDR metadata for surface");
                            cm.set_hdr_metadata(&create_hdr_metadata(
                                &cm.image_description(),
                                monitor,
                            ));
                        }
                        if needs_hdr_metadata_update {
                            log!(Info, "[CM] Updating HDR metadata from surface");
                            state.set_hdr_metadata(&cm.hdr_metadata());
                            monitor.hdr_metadata_from_surface.set(true);
                            hdr_metadata_set = true;
                        }
                        hdr_is_handled = true;
                        monitor.needs_hdr_update.set(false);
                    }
                }
            }

            // Do it here instead of disabling the block above to allow hdr -> hdr metadata changes in fullscreen
            if pautohdr.get() == 0 && !monitor.last_scanout.get().valid() {
                want_hdr = configured_hdr;
            }

            if !hdr_is_handled {
                let hdr_changed = monitor.in_hdr() != want_hdr;

                if hdr_changed && pautohdr.get() != 0 && !(monitor.in_hdr() && configured_hdr) {
                    let target_cm = if want_hdr {
                        if pautohdr.get() == 2 {
                            CmType::HdrEdid
                        } else {
                            CmType::Hdr
                        }
                    } else {
                        monitor.cm_type.get()
                    };
                    let target_sdr_eotf = monitor.sdr_eotf.get();
                    log!(
                        Info,
                        "[CM] Auto HDR: changing monitor cm to {}",
                        target_cm as u8
                    );
                    monitor.apply_cm_type(target_cm, target_sdr_eotf);
                    monitor.previous_fs_window.set(Wp::null()); // trigger CTM update
                }

                let wanted = if want_hdr {
                    create_hdr_metadata(monitor.image_description.get().pin().value(), monitor)
                } else {
                    no_hdr_metadata()
                };
                let current = state.state().hdr_metadata;

                // Required in order to clear stale HDR metadata
                let initial_sdr = !monitor.needs_hdr_update.get() && !want_hdr;
                let hdr_metadata_changed = want_hdr && !hdr_metadata_equal(&wanted, &current);

                if hdr_changed
                    || initial_sdr
                    || monitor.hdr_metadata_from_surface.get()
                    || hdr_metadata_changed
                {
                    if want_hdr {
                        log!(Info, "[CM] Updating HDR metadata from monitor");
                    } else {
                        log!(Info, "[CM] Restoring SDR mode");
                    }
                    state.set_hdr_metadata(&wanted);
                    monitor.hdr_metadata_from_surface.set(false);
                    hdr_metadata_set = true;
                }

                monitor.needs_hdr_update.set(true);
            }
        } else if monitor.in_hdr() {
            // HyperWM: HDR support went away (a rule turned it off, or the
            // EDID lost it) while the output still carries a PQ infoframe:
            // restore SDR, or the display keeps decoding the SDR picture as
            // PQ (docs/PICTURE.md).
            log!(Info, "[CM] HDR is no longer supported, restoring SDR mode");
            state.set_hdr_metadata(&no_hdr_metadata());
            monitor.hdr_metadata_from_surface.set(false);
            monitor.needs_hdr_update.set(false);
            hdr_metadata_set = true;
        }

        if hdr_metadata_set {
            crate::embed::events::output_color_changed(monitor);
        }

        let needs_wcg = monitor.wants_wide_color();
        if state.state().wide_color_gamut != needs_wcg {
            log!(
                Trace,
                "Setting wide color gamut {}",
                if needs_wcg { "on" } else { "off" }
            );
            state.set_wide_color_gamut(needs_wcg);

            // FIXME do not trust enabled10bit, auto switch to 10bit and back if needed
            if needs_wcg && !monitor.enabled_10bit.get() {
                log!(
                    Warn,
                    "Wide color gamut is enabled but the display is not in 10bit mode"
                );
                thread_local! {
                    static SHOWN: Cell<bool> = const { Cell::new(false) };
                }
                if !SHOWN.with(|s| s.replace(true)) {
                    use crate::i18n::engine::{I18nKeys, i18n_engine};
                    let vars: hyperwm_utils::i18n::i18n_engine::TranslationVarMap =
                        [("name".to_string(), monitor.name.get())]
                            .into_iter()
                            .collect();
                    crate::notification::notification_overlay::overlay()
                        .pin()
                        .add_notification(
                            &i18n_engine().localize(I18nKeys::NotifWideColorNot10b, &vars),
                            &ColorRgba::default(),
                            15000.0,
                            crate::shared_defs::Icons::Warning,
                            13.0,
                        );
                }
            }
        }

        if pct.get() != 0 {
            state.set_content_type(to_drm(if fullscreen_window.valid() {
                fullscreen_window.get_content_type()
            } else {
                ContentType::None
            }));
        }

        if fullscreen_window.downgrade() != monitor.previous_fs_window.get()
            || (!fullscreen_window.valid() && monitor.no_shader_ctm.get())
            || monitor.ctm_updated.get()
        {
            let interop = pnsinterop.get() == 1
                || (pnsinterop.get() == 2
                    && fullscreen_window.valid()
                    && fullscreen_window.get_content_type() == ContentType::None);
            let mut reset_ctm = !fullscreen_window.valid();
            if fullscreen_window.valid() {
                let fs_desc = monitor.get_fs_image_description();
                if pnonshader.get() == NoShader::Ignore as i64 {
                    reset_ctm = true;
                } else if let Some(fs_desc) = fs_desc.filter(|_| {
                    monitor.needs_cm()
                        && monitor.can_no_shader_cm(!monitor.last_scanout.get().expired())
                        && (pnonshader.get() != NoShader::Ondemand as i64
                            || !monitor.last_scanout.get().expired())
                }) {
                    log!(Info, "[CM] Updating fullscreen CTM");
                    monitor.no_shader_ctm.set(true);
                    monitor.ctm_updated.set(false);
                    let mut conversion = fs_desc
                        .pin()
                        .get_primaries()
                        .pin()
                        .convert_matrix(&monitor.image_description.get().pin().get_primaries());
                    let ctm = monitor.ctm.get();
                    if ctm != Mat3x3::identity() && interop {
                        let m = ctm.get_matrix();
                        let values = [
                            [m[0] as f64, m[1] as f64, m[2] as f64],
                            [m[3] as f64, m[4] as f64, m[5] as f64],
                            [m[6] as f64, m[7] as f64, m[8] as f64],
                        ];
                        conversion =
                            conversion.mul_matrix(&hyperwm_graphics::color::Matrix3::new(values));
                    }
                    let mat = *conversion.mat();
                    let ctm = Mat3x3::from_array([
                        mat[0][0] as f32,
                        mat[0][1] as f32,
                        mat[0][2] as f32,
                        mat[1][0] as f32,
                        mat[1][1] as f32,
                        mat[1][2] as f32,
                        mat[2][0] as f32,
                        mat[2][1] as f32,
                        mat[2][2] as f32,
                    ]);
                    state.set_ctm(&ctm);
                } else if !interop && monitor.ctm.get() != Mat3x3::identity() {
                    log!(Info, "[CM] Setting identity CTM");
                    monitor.no_shader_ctm.set(true);
                    monitor.ctm_updated.set(false);

                    state.set_ctm(&Mat3x3::identity());
                } else {
                    reset_ctm = true;
                }
            }

            if reset_ctm && monitor.no_shader_ctm.get() {
                log!(Info, "[CM] No fullscreen CTM, restoring previous one");
                monitor.no_shader_ctm.set(false);
                monitor.ctm_updated.set(true);
            }
        }

        if monitor.ctm_updated.get() && !monitor.no_shader_ctm.get() {
            monitor.ctm_updated.set(false);
            state.set_ctm(&monitor.ctm.get());
        }

        // the fullscreen surface's preferred description depends on the fullscreen window, see `get_preferred_image_description()`
        if pautohdr.get() != 0
            && monitor.supports_hdr()
            && fullscreen_window.downgrade() != monitor.auto_hdr_window.get()
            && let Some(cm) = crate::protocols::color_management::PROTO_COLOR_MANAGEMENT.try_pin()
        {
            monitor.auto_hdr_window.set(fullscreen_window.downgrade());
            cm.recheck_feedbacks();
        }

        monitor
            .previous_fs_window
            .set(fullscreen_window.downgrade());
    }

    /// Without the optional arguments.
    pub fn commit_pending_and_do_explicit_sync(&self, monitor: &MonitorSp) -> bool {
        self.commit_pending_and_do_explicit_sync_full(monitor, None, &Region::default())
    }

    pub fn commit_pending_and_do_explicit_sync_full(
        &self,
        monitor: &MonitorSp,
        damage: Option<Transaction>,
        rendered_damage: &Region,
    ) -> bool {
        use crate::output::output_commit_coordinator::{Frame, FrameKind, SubmitResult};
        use hyperwm_backend::output::output::OutputPresentationMode;

        self.handle_fullscreen_settings(monitor);

        let staged = if rendered_damage.empty() {
            monitor.commit_coordinator.take_staged_render()
        } else {
            None
        };

        let output = monitor.output.get();
        let frame = Frame {
            kind: FrameKind::Composed,
            damage,
            rendered_damage: match &staged {
                Some(staged) => staged.damage.copy(),
                None => rendered_damage.copy(),
            },
            rollback_swapchain: true,
            tearing: output.output_base().state.state().presentation_mode
                == OutputPresentationMode::Immediate,
            vrr: monitor.vrr_active.get(),
            copy_fb_prepared: match &staged {
                Some(staged) => staged.copy_fb_prepared,
                None => monitor.needs_a_copy_fb(),
            },
            ..Frame::default()
        };

        let result = monitor.commit_coordinator.submit(frame);
        let ok = result != SubmitResult::Failed;
        if !ok {
            log!(Trace, "Monitor state commit failed");
        }

        ok
    }

    pub fn render_workspace(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        now: &SteadyTp,
        geometry: &CBox,
    ) {
        let mut translate = Vector2D::new(geometry.x, geometry.y);
        let ts = monitor.transformed_size.get();
        let mut scale = (geometry.w / ts.x) as f32;

        if ((geometry.w / geometry.h) - (ts.x / ts.y)).abs() >= 0.01 {
            log!(
                Err,
                "Ignoring geometry in render_workspace: aspect ratio mismatch"
            );
            scale = 1.0;
            translate = Vector2D::default();
        }

        self.render_all_clients_for_workspace(ctx, monitor, workspace, now, &translate, scale);
    }

    pub fn render_workspace_scene(
        &self,
        ctx: &RenderContext,
        workspace: &WorkspaceSp,
        now: &SteadyTp,
        mode: SceneMode,
    ) {
        if mode == SceneMode::Monitor || !workspace.valid() {
            return;
        }

        let monitor = workspace.monitor.get().lock();
        if !monitor.valid() {
            return;
        }

        // Selection only: use the owner's geometry without relayout or workspace activation.
        self.render_all_clients_for_workspace_mode(
            ctx,
            &monitor,
            workspace,
            now,
            mode,
            &Vector2D::default(),
            1.0,
        );
    }

    pub fn send_frame_events_to_workspace(
        &self,
        monitor: &MonitorSp,
        workspace: &WorkspaceSp,
        now: &SteadyTp,
    ) {
        for view in
            crate::desktop::view::global_view_methods::get_views_for_workspace(workspace.clone())
        {
            if !view.mapped() || !view.accepts_input() || !view.resource().valid() {
                continue;
            }

            if let Some(alpha) =
                hyperwm_utils::memory::dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view)
                    .try_deref()
                && !alpha.alpha_non_zero()
            {
                continue;
            }

            // HyperWM: hidden windows get no frame callbacks (docs/HOME.md, docs/BACKGROUND.md).
            let window = crate::desktop::view::window::window::Window::from_view(&view);
            if window.valid() && crate::home::hidden_state::window_hidden(&window) {
                continue;
            }

            view.wl_surface().resource().frame(now);
        }

        // HyperWM: the desks the overview shows on this monitor get their frame events too (docs/OVERVIEW.md section 1 item 1).
        crate::overview::render::send_frame_callbacks(monitor, now.as_millis() as u32);
    }

    /// A null monitor sends the regular tranche again.
    pub fn set_surface_scanout_mode(&self, surface: Sp<WlSurfaceResource>, monitor: MonitorSp) {
        let Some(linux_dma) = crate::protocols::linux_dmabuf::PROTO_LINUX_DMA.try_pin() else {
            return;
        };

        linux_dma.update_scanout_tranche(surface, monitor);
    }

    pub fn render_drag_icon(&self, ctx: &RenderContext, monitor: &MonitorSp, time: &SteadyTp) {
        if let Some(data) = crate::protocols::core::data_device::PROTO_DATA.try_pin() {
            data.render_dnd(ctx, monitor.clone(), time);
        }
    }

    /// Sets the cursor surface.
    pub fn set_cursor_surface(&self, surface: Sp<WlSurface>, hotspot_x: i32, hotspot_y: i32) {
        self.set_cursor_surface_full(surface, hotspot_x, hotspot_y, false);
    }

    pub fn set_cursor_surface_full(
        &self,
        surface: Sp<WlSurface>,
        hotspot_x: i32,
        hotspot_y: i32,
        force: bool,
    ) {
        self.cursor_has_surface
            .set(surface.valid() && surface.resource().valid());

        {
            let mut data = self.last_cursor_data.borrow_mut();
            data.name = String::new();
            data.surf = Some(surface.clone());
            data.hotspot_x = hotspot_x;
            data.hotspot_y = hotspot_y;
        }

        if self.cursor_hidden.get() && !force {
            return;
        }

        if let Some(cursor) = crate::pointer::cursor::cursor_manager::mgr().try_pin() {
            cursor.set_cursor_surface(surface, Vector2D::new(hotspot_x as f64, hotspot_y as f64));
        }
    }

    pub fn set_cursor_from_name(&self, name: &str) {
        self.set_cursor_from_name_full(name, false);
    }

    pub fn set_cursor_from_name_full(&self, name: &str, force: bool) {
        self.cursor_has_surface.set(true);

        if name == self.last_cursor_data.borrow().name && !force {
            return;
        }

        self.last_cursor_data.borrow_mut().name = name.to_string();

        let new_shape = cursor_shape_or_default(name);

        {
            let mut data = self.last_cursor_data.borrow_mut();
            if new_shape != data.shape {
                data.shape_previous = data.shape;
                data.switched_timer.reset();
            }

            data.shape = new_shape;

            data.surf = None;
        }

        if self.cursor_hidden.get() && !force {
            return;
        }

        if let Some(cursor) = crate::pointer::cursor::cursor_manager::mgr().try_pin() {
            cursor.set_cursor_from_name(name);
        }
    }

    pub fn ensure_cursor_rendering_mode(&self) {
        use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

        let pinvisible = ConfigValue::<Integer>::new("cursor:invisible");
        let pcursortimeout = ConfigValue::<Float>::new("cursor:inactive_timeout");
        let phideontouch = ConfigValue::<Integer>::new("cursor:hide_on_touch");
        let phideontablet = ConfigValue::<Integer>::new("cursor:hide_on_tablet");
        let phideonkey = ConfigValue::<Integer>::new("cursor:hide_on_key_press");

        let mut c = self.cursor_hidden_conditions.get();
        if pcursortimeout.get() <= 0.0 {
            c.hidden_on_timeout = false;
        }
        if phideontouch.get() == 0 {
            c.hidden_on_touch = false;
        }
        if phideontablet.get() == 0 {
            c.hidden_on_tablet = false;
        }
        if phideonkey.get() == 0 {
            c.hidden_on_keyboard = false;
        }

        if pcursortimeout.get() > 0.0
            && let Some(im) = crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin()
        {
            c.hidden_on_timeout =
                pcursortimeout.get() < im.last_cursor_movement.borrow().get_seconds();
        }
        self.cursor_hidden_conditions.set(c);

        self.cursor_hidden_by_condition.set(
            c.hidden_on_timeout || c.hidden_on_touch || c.hidden_on_tablet || c.hidden_on_keyboard,
        );

        let captured = crate::protocols::input_capture::PROTO_INPUT_CAPTURE
            .try_pin()
            .is_some_and(|p| p.is_captured());
        let hide = self.cursor_hidden_by_condition.get() || pinvisible.get() != 0 || captured;

        if hide == self.cursor_hidden.get() {
            return;
        }

        if hide {
            log!(Debug, "Hiding the cursor (compositor-mandated)");
        } else {
            log!(Debug, "Showing the cursor (compositor-mandated)");
        }

        if let Some(pointer) = crate::pointer::pointer_manager::mgr().try_pin() {
            for m in crate::state::monitor_state::monitor_state().monitors() {
                if !pointer.software_locked_for(m.clone()) {
                    continue;
                }

                pointer.damage_cursor(m.clone(), m.should_skip_schedule_frame_on_mouse_event());
            }
        }

        self.set_cursor_hidden(hide);
    }

    /// Sets the cursor hidden.
    pub fn set_cursor_hidden(&self, hide: bool) {
        if hide == self.cursor_hidden.get() {
            return;
        }

        self.cursor_hidden.set(hide);

        if hide {
            if let Some(pointer) = crate::pointer::pointer_manager::mgr().try_pin() {
                pointer.reset_cursor_image(true);
            }
            return;
        }

        let (surf, hotspot_x, hotspot_y, name) = {
            let data = self.last_cursor_data.borrow();
            (
                data.surf.clone(),
                data.hotspot_x,
                data.hotspot_y,
                data.name.clone(),
            )
        };
        if let Some(surf) = surf {
            self.set_cursor_surface_full(surf, hotspot_x, hotspot_y, true);
        } else if !name.is_empty() {
            self.set_cursor_from_name_full(&name, true);
        } else {
            self.set_cursor_from_name_full("left_ptr", true);
        }
    }

    pub fn should_render_cursor(&self) -> bool {
        !self.cursor_hidden.get() && self.cursor_has_surface.get()
    }

    /// Average, maximum and minimum of the debug overlay's last render times.
    pub fn get_render_times(&self, monitor: &MonitorSp) -> (f32, f32, f32) {
        let times = seams::debug_overlay_last_render_times(monitor);

        let mut avg_render_time = 0.0f32;
        let mut max_render_time = 0.0f32;
        let mut min_render_time = 9999.0f32;
        for rt in &times {
            max_render_time = rt.max(max_render_time);
            min_render_time = rt.min(min_render_time);
            avg_render_time += rt;
        }
        avg_render_time /= if times.is_empty() {
            1.0
        } else {
            times.len() as f32
        };

        (avg_render_time, max_render_time, min_render_time)
    }

    pub fn initiate_manual_crash(&self) {
        crate::notification::notification_overlay::overlay()
            .pin()
            .add_notification(
                "Manual crash initiated. Farewell...",
                &ColorRgba::from_hex(0),
                5000.0,
                crate::shared_defs::Icons::Info,
                13.0,
            );

        if let Some(compositor) = crate::compositor::G_COMPOSITOR.try_pin()
            && let Some(event_loop) = compositor.wl_event_loop.get()
            && let Ok(source) = event_loop.add_timer(handle_crash_loop)
        {
            let _ = source.timer_update(1000);
            self.crashing_loop.set(Some(source));
        }

        self.crashing_in_progress.set(true);
        self.crashing_distort.set(0.5);

        self.global_timer.borrow_mut().reset();

        // turn damage tracking off (`debug:damage_tracking` = 0)
        if let Some(mgr) = crate::config::config_manager::mgr()
            && let Some(slot) = mgr.get_config_slot("debug:damage_tracking")
        {
            slot.set_data(hyperwm_config::config_value::ConfigData::Int(0));
        }
    }

    pub fn get_or_create_renderbuffer(
        &self,
        buffer: Sp<dyn IBuffer>,
        fmt: u32,
    ) -> Sp<dyn IRenderbuffer> {
        if !self.has_backend() {
            return Sp::null();
        }
        self.backend.get_or_create_renderbuffer(self, buffer, fmt)
    }

    pub fn begin_full_fake_render(
        &self,
        monitor: &MonitorSp,
        damage: &mut Region,
        fb: Sp<dyn IFramebuffer>,
    ) -> bool {
        if self.context.active() {
            // The null arguments of the nested begin are never consulted (the nested begin returns before reading them).
            log!(
                Err,
                "Cannot begin rendering while a render context is active"
            );
            return false;
        }
        self.begin_render(
            monitor,
            damage,
            RenderMode::FullFake,
            Sp::null(),
            fb,
            true,
            &RenderOptions::default(),
            None,
        )
    }

    pub fn begin_render_to_buffer(
        &self,
        monitor: &MonitorSp,
        damage: &mut Region,
        buffer: Sp<dyn ICompositorBuffer>,
        simple: bool,
    ) -> bool {
        if self.context.active() {
            log!(
                Err,
                "Cannot begin rendering while a render context is active"
            );
            return false;
        }
        self.begin_render(
            monitor,
            damage,
            RenderMode::ToBuffer,
            buffer,
            Sp::null(),
            simple,
            &RenderOptions::default(),
            None,
        )
    }

    pub fn on_renderbuffer_destroy(&self, rb: &dyn IRenderbuffer) {
        let target = rb as *const dyn IRenderbuffer as *const ();
        self.renderbuffers.erase_if(|other| {
            other
                .try_deref()
                .is_some_and(|o| std::ptr::eq(o as *const dyn IRenderbuffer as *const (), target))
        });
    }

    pub fn add_window_to_render_unfocused(&self, window: WindowSp) {
        let pfps = ConfigValue::<Integer>::new("misc:render_unfocused_fps");

        if pfps.get() <= 0 {
            return;
        }

        let window_ref = window.downgrade();
        if self.render_unfocused.any(|w| *w == window_ref) {
            return;
        }

        self.render_unfocused.push(window_ref);

        let timer = self.render_unfocused_timer.get();
        if timer.valid() && timer.expires.get().is_none() {
            timer.update_timeout(Some(std::time::Duration::from_millis(
                1000 / pfps.get() as u64,
            )));
        }
    }

    pub fn make_snapshot_fb_window(&self, window: WindowSp) -> Sp<dyn IFramebuffer> {
        self.make_snapshot_fb_window_mode(window, SceneMode::Monitor)
    }

    pub fn make_snapshot_fb_window_mode(
        &self,
        window: WindowSp,
        mode: SceneMode,
    ) -> Sp<dyn IFramebuffer> {
        if self.context.active() {
            return Sp::null();
        }

        let workspace = mode != SceneMode::Monitor;
        if workspace
            && !crate::managers::screenshare::screenshare_manager::mgr()
                .try_pin()
                .is_some_and(|m| m.needs_workspace_capture_snapshot(&window))
        {
            return Sp::null();
        }

        // we trust the window is valid.
        let pmonitor = window.monitor.get().lock();

        if !pmonitor.valid()
            || !pmonitor.output.get().valid()
            || pmonitor.pixel_size.get().x <= 0.0
            || pmonitor.pixel_size.get().y <= 0.0
        {
            return Sp::null();
        }

        if !workspace && !self.should_render_window(&window) {
            return Sp::null(); // ignore, window is not being rendered
        }

        log!(Debug, "renderer: making a snapshot of {:x}", window.addr());

        // we need to "damage" the entire monitor
        // so that we render the entire window
        // this is temporary, doesn't mess with the actual damage
        let ts = pmonitor.transformed_size.get();
        let mut fake_damage = Region::from_box(&CBox::new(
            0.0,
            0.0,
            (ts.x as i32) as f64,
            (ts.y as i32) as f64,
        ));

        let pframebuffer = self.create_fb(if workspace {
            "workspace window snapshot"
        } else {
            "window snapshot"
        });

        if !pframebuffer.valid()
            || !pframebuffer.alloc(
                ts.x as i32,
                ts.y as i32,
                if workspace {
                    DRM_FORMAT_ARGB8888
                } else {
                    snapshot_format(&pmonitor)
                },
            )
        {
            return Sp::null();
        }
        pframebuffer.set_image_description(if workspace {
            default_srgb_image_description()
        } else {
            pmonitor.work_buffer_image_description()
        });

        let mut options = RenderOptions::default();
        if workspace {
            options.scene_resources = make_shared(SceneResources::new_isolated(
                self.create_fb("workspace snapshot blur"),
                Some(SceneBufferDescription {
                    format: DRM_FORMAT_ARGB8888,
                    image_description: default_srgb_image_description(),
                }),
            ));
        }

        if !self.begin_render(
            &pmonitor,
            &mut fake_damage,
            RenderMode::FullFake,
            Sp::null(),
            pframebuffer.clone(),
            true,
            &options,
            None,
        ) {
            return Sp::null();
        }
        let mut cleanup = AbortRenderGuard::new(self);

        self.context.rendering_snapshot.set(true);
        self.context.rendering_capture.set(workspace);
        self.context.block_surface_feedback.set(workspace);

        self.draw_clear(
            &self.context,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );
        self.start_render_pass(&self.context);

        log!(Debug, "renderer: cleared a snapshot of {:x}", window.addr());

        let presentation = resolve_window_snapshot_presentation(
            window.presentation().render_presentation_mode(mode),
        );
        self.render_window(
            &self.context,
            &window,
            &pmonitor,
            &presentation,
            &steady_now(),
            !window.backend().traits().suggests_no_border,
            RenderPassMode::All,
            false,
            false,
        );

        log!(
            Debug,
            "renderer: rendered a snapshot of {:x}",
            window.addr()
        );

        cleanup.done = true;
        self.end_render(None);

        log!(Debug, "renderer: made a snapshot of {:x}", window.addr());

        pframebuffer
    }

    pub fn make_snapshot_fb_layer(&self, layer: LayerSurfaceSp) -> Sp<dyn IFramebuffer> {
        if self.context.active() {
            return Sp::null();
        }

        // we trust the window is valid.
        let pmonitor = layer.monitor.get().lock();

        if !pmonitor.valid()
            || !pmonitor.output.get().valid()
            || pmonitor.pixel_size.get().x <= 0.0
            || pmonitor.pixel_size.get().y <= 0.0
        {
            return Sp::null();
        }

        log!(
            Debug,
            "renderer: making a snapshot of layer {:x}",
            layer.addr()
        );

        // we need to "damage" the entire monitor
        // so that we render the entire window
        // this is temporary, doesn't mess with the actual damage
        let ts = pmonitor.transformed_size.get();
        let mut fake_damage = Region::from_box(&CBox::new(
            0.0,
            0.0,
            (ts.x as i32) as f64,
            (ts.y as i32) as f64,
        ));

        let pframebuffer = self.create_fb("layer snapshot");
        if !pframebuffer.valid() {
            return Sp::null();
        }

        pframebuffer.alloc(ts.x as i32, ts.y as i32, snapshot_format(&pmonitor));
        pframebuffer.set_image_description(pmonitor.work_buffer_image_description());

        if !self.begin_full_fake_render(&pmonitor, &mut fake_damage, pframebuffer.clone()) {
            return Sp::null();
        }
        let mut cleanup = AbortRenderGuard::new(self);

        self.context.rendering_snapshot.set(true);

        self.draw_clear(
            &self.context,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );
        self.start_render_pass(&self.context);

        log!(
            Debug,
            "renderer: cleared a snapshot of layer {:x}",
            layer.addr()
        );

        // draw the layer
        self.render_layer(
            &self.context,
            &layer,
            &pmonitor,
            &steady_now(),
            false,
            false,
            false,
        );

        log!(
            Debug,
            "renderer: rendered a snapshot of layer {:x}",
            layer.addr()
        );

        cleanup.done = true;
        self.end_render(None);

        log!(
            Debug,
            "renderer: made a snapshot of layer {:x}",
            layer.addr()
        );

        pframebuffer
    }

    pub fn make_snapshot_fb_popup_monitor(&self, popup: Wp<Popup>) -> Sp<dyn IFramebuffer> {
        self.make_snapshot_fb_popup(popup, SceneMode::Monitor)
    }

    pub fn make_snapshot_fb_popup(
        &self,
        popup: Wp<Popup>,
        mode: SceneMode,
    ) -> Sp<dyn IFramebuffer> {
        if self.context.active() {
            return Sp::null();
        }

        let workspace = mode != SceneMode::Monitor;
        let popup = popup.lock();
        let window = popup.window_owner();
        if workspace
            && (!crate::managers::screenshare::screenshare_manager::mgr()
                .try_pin()
                .is_some_and(|m| m.needs_workspace_capture_snapshot(&window))
                || !should_render_popup(&popup, true))
        {
            return Sp::null();
        }

        // we trust the window is valid.
        let pmonitor = popup.get_monitor();

        if !pmonitor.valid()
            || !pmonitor.output.get().valid()
            || pmonitor.pixel_size.get().x <= 0.0
            || pmonitor.pixel_size.get().y <= 0.0
        {
            return Sp::null();
        }

        if !workspace
            && (!popup.mapped()
                || !popup.accepts_input()
                || !IAlphaModifiable::alpha_non_zero(&*popup))
        {
            return Sp::null();
        }

        log!(Debug, "renderer: making a snapshot of {:x}", popup.addr());

        let ts = pmonitor.transformed_size.get();
        let mut fake_damage = Region::from_box(&CBox::new(0.0, 0.0, ts.x, ts.y));

        let pframebuffer = self.create_fb(if workspace {
            "workspace popup snapshot"
        } else {
            "popup shapshot"
        });

        if !pframebuffer.valid()
            || !pframebuffer.alloc(
                ts.x as i32,
                ts.y as i32,
                if workspace {
                    DRM_FORMAT_ARGB8888
                } else {
                    snapshot_format(&pmonitor)
                },
            )
        {
            return Sp::null();
        }
        pframebuffer.set_image_description(if workspace {
            default_srgb_image_description()
        } else {
            pmonitor.work_buffer_image_description()
        });

        let mut options = RenderOptions::default();
        if workspace {
            options.scene_resources = make_shared(SceneResources::new_isolated(
                self.create_fb("workspace snapshot blur"),
                Some(SceneBufferDescription {
                    format: DRM_FORMAT_ARGB8888,
                    image_description: default_srgb_image_description(),
                }),
            ));
        }

        if !self.begin_render(
            &pmonitor,
            &mut fake_damage,
            RenderMode::FullFake,
            Sp::null(),
            pframebuffer.clone(),
            true,
            &options,
            None,
        ) {
            return Sp::null();
        }
        let mut cleanup = AbortRenderGuard::new(self);

        self.context.rendering_snapshot.set(true);
        self.context.rendering_capture.set(workspace);
        self.context.block_surface_feedback.set(workspace);

        let ctx = &self.context;
        self.draw_clear(
            ctx,
            &ClearData {
                color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );

        let mut renderdata = SurfaceRenderData {
            pos: popup.coords_global(),
            alpha: 1.0,
            dont_round: true, // don't round popups
            monitor: pmonitor.downgrade(),
            squish_oversized: false, // don't squish popups
            popup: true,
            blur: false,
            when: steady_now(),
            ..SurfaceRenderData::default()
        };

        if workspace {
            renderdata.workspace_presentation =
                window.presentation().render_presentation_mode(mode);
            // `coords_global()` contains the raw window position, without workspace offsets.
            renderdata.pos += renderdata.workspace_presentation.floating_offset
                - window.backend().geometry().box_.pos();
            renderdata.alpha = if window.rule_applicator.opaque().borrow().value_or_default() {
                1.0
            } else {
                renderdata.workspace_presentation.alpha
            };
            renderdata.fade_alpha = renderdata.workspace_presentation.fade_alpha;
            renderdata.window = window.clone();
            renderdata.use_nearest_neighbor = window
                .rule_applicator
                .nearest_neighbor()
                .borrow()
                .value_or_default();
        }

        popup
            .wl_surface()
            .resource()
            .breadthfirst(&mut |s, offset| {
                let (texture, size) = {
                    let current = s.current.borrow();
                    (current.texture.clone(), current.size)
                };
                if !texture.valid() {
                    return;
                }

                if size.x < 1.0 || size.y < 1.0 {
                    return;
                }

                renderdata.local_pos = *offset;
                renderdata.texture = texture;
                renderdata.surface = s;
                renderdata.main_surface = false;
                Self::add_pass_element(
                    ctx,
                    Self::element(SurfacePassElement::new(renderdata.clone())),
                );
                renderdata.surface_counter += 1;
            });

        cleanup.done = true;
        self.end_render(None);

        pframebuffer
    }

    pub fn render_fadeouts(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        plane: crate::desktop::state::fadeout::FadeoutPlane,
        workspace: WorkspaceSp,
    ) {
        self.render_fadeouts_mode(ctx, monitor, plane, workspace, SceneMode::Monitor);
    }

    pub(crate) fn render_fadeouts_mode(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        plane: crate::desktop::state::fadeout::FadeoutPlane,
        workspace: WorkspaceSp,
        mode: SceneMode,
    ) {
        if !monitor.valid() {
            return;
        }

        if mode != SceneMode::Monitor && !workspace.valid() {
            return;
        }

        let mut fadeouts = Vec::new();
        for fadeout in crate::desktop::state::fading_out_state::fading_out_state().fadeouts() {
            if !fadeout.valid() || fadeout.monitor() != monitor.downgrade() {
                continue;
            }

            let source = fadeout.source();
            if !ctx.should_render_content(source.no_screen_share) {
                continue;
            }

            if crate::render::scene::scene_selection::scene_fadeout_plane(
                mode,
                fadeout.plane(),
                source.pinned,
            ) != plane
            {
                continue;
            }

            if mode == SceneMode::Monitor {
                let fw = fadeout.workspace();
                if fw.valid() && fw != workspace.downgrade() {
                    continue;
                }
            } else if !crate::render::scene::scene_selection::scene_selects_fadeout(
                mode,
                source.type_,
                source.workspace.valid() && source.workspace == workspace.downgrade(),
                source.pinned,
            ) {
                continue;
            }

            fadeouts.push(fadeout);
        }

        fadeouts.sort_by_key(|f| f.z_index());

        let ts = monitor.transformed_size.get();
        let fake_damage = Region::from_box(&CBox::new(0.0, 0.0, ts.x, ts.y));
        for fadeout in &fadeouts {
            let fb = fadeout.framebuffer_mode(mode);
            if !fb.valid() || !fb.get_texture().valid() {
                continue;
            }

            let effects = fadeout.effects();

            if effects.dim_around_alpha > 0.0 {
                let data = RectData {
                    box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                    color: ColorRgba::new(0.0, 0.0, 0.0, effects.dim_around_alpha),
                    ..RectData::default()
                };
                Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
            }

            if let Some(pre_blur) = effects.pre_blur {
                let data = RectData {
                    box_: pre_blur.box_,
                    color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
                    blur: true,
                    blur_a: pre_blur.alpha,
                    round: pre_blur.round,
                    rounding_power: pre_blur.rounding_power,
                    xray: pre_blur.xray,
                    ..RectData::default()
                };
                Self::add_pass_element(ctx, Self::element(RectPassElement::new(data)));
            }

            let data = TexRenderData {
                tex: fb.get_texture(),
                box_: fadeout.render_box(),
                a: fadeout.alpha(),
                damage: fake_damage.copy(),
                blur: effects.texture_blur.enabled,
                blur_a: effects.texture_blur.alpha,
                force_blur_blend: effects.texture_blur.force_blend,
                blur_shape_invalid: true,
                ignore_alpha: effects.texture_blur.ignore_alpha,
                block_blur_optimization: effects.texture_blur.block_blur_optimization,
                // HyperWM: the embedded shell's clip of a fadeout its unmap effect holds.
                clip_box: fadeout.clip_box(),
                ..TexRenderData::default()
            };

            Self::add_pass_element(ctx, Self::element(TexPassElement::new(data)));
        }
    }

    pub fn work_buffer_image_description(&self, ctx: &RenderContext) -> PImageDescription {
        let resources = ctx.scene_resources();
        if resources.valid()
            && let Some(description) = resources.buffer_description()
        {
            return description.image_description.clone();
        }

        let monitor = ctx.data.borrow().monitor.clone();
        let Some(monitor) = monitor.try_pin() else {
            return linear_image_description();
        };

        monitor.work_buffer_image_description()
    }

    /// Returns the converted color.
    pub fn get_converted_color(&self, ctx: &RenderContext, color: &ColorRgba) -> ColorRgba {
        let current_fb = ctx.data.borrow().current_fb.clone();
        let descr = if current_fb.valid() {
            current_fb.image_description()
        } else {
            self.work_buffer_image_description(ctx)
        };

        if !descr.valid() {
            log!(Err, "get_converted_color: failed to get image description");
            return *color;
        }

        let (min, max, brightness, saturation, monitor_description_id) =
            match ctx.data.borrow().monitor.try_pin() {
                Some(m) => (
                    m.sdr_min_luminance.get(),
                    m.sdr_max_luminance.get(),
                    m.sdr_brightness.get(),
                    m.sdr_saturation.get(),
                    m.image_description.get().try_pin().map_or(0, |d| d.id()),
                ),
                None => (-1.0, -1, 1.0, 1.0, 0),
            };
        let key = ColorConversionKey {
            color: [
                color.r.to_bits(),
                color.g.to_bits(),
                color.b.to_bits(),
                color.a.to_bits(),
            ],
            target_id: descr.pin().id(),
            monitor_description_id,
            sdr_min_luminance: min.to_bits(),
            sdr_max_luminance: max,
            sdr_brightness: brightness.to_bits(),
            sdr_saturation: saturation.to_bits(),
        };

        let cached = COLOR_CONVERSION_CACHE.with(|cache| {
            let mut cache = cache.borrow_mut();
            if cache.len() >= MAX_COLOR_CONVERSION_CACHE_SIZE {
                cache.clear();
            }
            cache.get(&key).copied()
        });
        if let Some(converted) = cached {
            return converted;
        }

        let settings = self.get_cm_settings(
            ctx,
            default_srgb_image_description(),
            descr.clone(),
            Sp::null(),
            true,
            min,
            max,
            false,
        );
        let converted =
            convert_color_rgba(color, &default_srgb_image_description(), &descr, &settings);
        COLOR_CONVERSION_CACHE.with(|cache| {
            cache.borrow_mut().insert(key, converted);
        });

        converted
    }

    /// "Permission denied to share screen".
    pub fn screencopy_denied_texture(&self) -> Sp<dyn ITexture> {
        self.assets.screencopy_denied_texture.get()
    }

    pub fn reload_shaders(&self, path: &str) -> bool {
        self.has_backend() && self.backend.reload_shaders(self, path)
    }

    pub fn refresh_blur_provider(&self) {
        if self.has_backend() {
            self.backend.refresh_blur_provider(self)
        }
    }

    /// Whether a render pass is in progress.
    pub fn context_active(&self) -> bool {
        self.context.active()
    }
}

/// Of a nested draw (see the file header): binds the previous framebuffer again when dropped.
struct BindingGuard<'a> {
    renderer: &'a Renderer,
    ctx: &'a RenderContext,
    fb: Sp<dyn IFramebuffer>,
}

impl<'a> BindingGuard<'a> {
    fn new(
        renderer: &'a Renderer,
        ctx: &'a RenderContext,
        fb: Sp<dyn IFramebuffer>,
    ) -> BindingGuard<'a> {
        BindingGuard { renderer, ctx, fb }
    }
}

impl Drop for BindingGuard<'_> {
    fn drop(&mut self) {
        let fb = std::mem::take(&mut self.fb);
        if fb.valid() {
            fb.bind();
            let _ = (self.renderer, self.ctx);
        }
    }
}

/// The blend guard.
struct BlendGuard<'a> {
    renderer: &'a Renderer,
    saved: bool,
}

impl Drop for BlendGuard<'_> {
    fn drop(&mut self) {
        self.renderer.blend(self.saved);
    }
}

/// The cursor shape of the name `name`, or the default shape for a name that is not in the shape table.
pub fn cursor_shape_or_default(name: &str) -> u32 {
    use crate::helpers::cursor_shapes::CURSOR_SHAPE_NAMES;

    match CURSOR_SHAPE_NAMES.iter().position(|n| *n == name) {
        Some(i) => i as u32,
        None => {
            // shapes of wp_cursor_shape_device_v1
            const N_RESIZE: u32 = 19;
            const S_RESIZE: u32 = 23;
            const W_RESIZE: u32 = 25;
            const E_RESIZE: u32 = 20;
            const NW_RESIZE: u32 = 21;
            const SW_RESIZE: u32 = 24;
            const NE_RESIZE: u32 = 22;
            const SE_RESIZE: u32 = 26;
            match name {
                "top_side" => N_RESIZE,
                "bottom_side" => S_RESIZE,
                "left_side" => W_RESIZE,
                "right_side" => E_RESIZE,
                "top_left_corner" => NW_RESIZE,
                "bottom_left_corner" => SW_RESIZE,
                "top_right_corner" => NE_RESIZE,
                "bottom_right_corner" => SE_RESIZE,
                _ => CURSOR_SHAPE_DEFAULT,
            }
        }
    }
}

fn handle_crash_loop() -> i32 {
    let Some(renderer) = G_RENDERER.try_pin() else {
        return 1;
    };
    crate::notification::notification_overlay::overlay()
        .pin()
        .add_notification(
            &format!(
                "HyperWM will crash in {}s.",
                10 - (renderer.crashing_distort.get() * 2.0) as i32
            ),
            &ColorRgba::from_hex(0),
            5000.0,
            crate::shared_defs::Icons::Info,
            13.0,
        );

    renderer
        .crashing_distort
        .set(renderer.crashing_distort.get() + 0.5);

    if renderer.crashing_distort.get() >= 5.5 {
        // SAFETY: raising SIGABRT is what the manual crash is for.
        unsafe { libc::raise(libc::SIGABRT) };
    }

    if let Some(source) = renderer.crashing_loop.borrow().as_ref() {
        let _ = source.timer_update(1000);
    }

    1
}

/// The calls of the renderer into other units of this fleet (decorations,
/// transformers-effects, overview-render, overlays, pass-scene), in one place.
mod seams {
    use crate::desktop::desktop_types::MonitorSp;
    use crate::desktop::desktop_types::WindowSp;
    use crate::render::context::RenderContext;
    use crate::render::pass::pass_element::IPassElement;
    use crate::render::pass::surface_pass_element::SurfaceRenderData;
    use crate::render::pass::tex_pass_element::MotionBlurData;
    use crate::render::window_render_presentation::WindowRenderPresentation;
    use hyperwm_utils::math::CBox;
    use hyperwm_utils::memory::Up;

    pub(super) use crate::render::decorations::i_window_decoration::DecorationLayer;

    /// Draws the decorations of `window` that are on `layer`.
    pub(super) fn draw_decorations(
        window: &WindowSp,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
        layer: DecorationLayer,
    ) {
        for wd in window.presentation().decorations() {
            if wd.get_decoration_layer() != layer {
                continue;
            }

            wd.draw(ctx, monitor.clone(), a, presentation);
        }
    }

    pub(super) fn pre_window_render(
        window: &WindowSp,
        ctx: &RenderContext,
        renderdata: &mut SurfaceRenderData,
    ) {
        window.effects().pre_window_render(ctx, renderdata);
    }

    pub(super) fn amend_transformed_render_data(
        window: &WindowSp,
        ctx: &RenderContext,
        transformed_box: &CBox,
        motion_blur: &mut MotionBlurData,
        presentation: &WindowRenderPresentation,
    ) {
        window.effects().amend_transformed_render_data(
            ctx,
            transformed_box,
            Some(motion_blur),
            presentation,
        );
    }

    /// The overview's pass element for `monitor` (docs/PICTURE.md section 4.9): its scene while it shows there.
    pub(super) fn overview_element(monitor: &MonitorSp) -> Option<Up<dyn IPassElement>> {
        crate::render::pass::overview_pass_element::OverviewPassElement::scene_element(monitor)
            .map(crate::render::pass::overview_pass_element::OverviewPassElement::boxed)
    }

    /// The overview's navigation card on `monitor` while it shows there, drawn above the overlay layer
    /// (docs/PICTURE.md section 4.9).
    pub(super) fn overview_card_element(monitor: &MonitorSp) -> Option<Up<dyn IPassElement>> {
        crate::render::pass::overview_pass_element::OverviewPassElement::card_element(monitor)
            .map(crate::render::pass::overview_pass_element::OverviewPassElement::boxed)
    }

    pub(super) fn debug_overlay_frame_data(monitor: &MonitorSp) {
        crate::debug::overlay::overlay().pin().frame_data(monitor);
    }

    pub(super) fn debug_overlay_draw(ctx: &RenderContext) {
        crate::debug::overlay::overlay().pin().draw(ctx);
    }

    pub(super) fn debug_overlay_render_data(monitor: &MonitorSp, duration_us: f32) {
        crate::debug::overlay::overlay()
            .pin()
            .render_data(monitor, duration_us);
    }

    pub(super) fn debug_overlay_render_data_no_overlay(monitor: &MonitorSp, duration_us: f32) {
        crate::debug::overlay::overlay()
            .pin()
            .render_data_no_overlay(monitor, duration_us);
    }

    pub(super) fn debug_overlay_last_render_times(monitor: &MonitorSp) -> Vec<f32> {
        crate::debug::overlay::overlay()
            .pin()
            .monitor_overlay(monitor)
            .last_render_times()
    }

    pub(super) fn notification_overlay_draw(ctx: &RenderContext, monitor: &MonitorSp) {
        crate::notification::notification_overlay::overlay()
            .pin()
            .draw(ctx, monitor);
    }

    pub(super) fn error_overlay_draw(ctx: &RenderContext) {
        crate::error_overlay::overlay::overlay().pin().draw(ctx);
    }
}
