// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The naming here is a bit confusing. The pointer manager manages the _position_
// and _displaying_ of the cursor, but the cursor manager _only_ manages the
// actual image (texture) and size of the cursor.
//
// The global pointer manager is a thread-local `Global`: the first call of `mgr()` on a thread creates the manager, the compositor's startup replaces it (`mgr().set(make_unique_cyclic(PointerManager::new))`) and its teardown resets it.
// An output without a backend (the fake outputs of tests) has no cursor plane: `backend_has_pointer` is false for it instead of dereferencing the null backend.
// The constructor's hooks need a shared `this`: `PointerManager::new(this)` is built with `make_unique_cyclic`.
// The cursor image embeds the cursor image data as `data` (with `Deref`). `current_cursor_image()` returns a copy of the data and `current_cursor_surface()` the surface, instead of a reference to the private member.
// `cursor_image_for_monitor` returns an index into the further images (`None` for the representative) that `image_for` reads and `cursor_texture_for` updates in place.
// `CairoMatrix` holds the six coefficients of an affine matrix and its point transform; there is no cairo.
// The renderer is reached through `G_RENDERER.try_pin()` (none is installed in tests that create none: no texture, no damage, the cursor is not rendered, no hardware cursor buffer).
// `render_software_cursors_for` draws into the renderer's context (`G_RENDERER.pin().context()`); the signature keeps no context parameter.
// The CPU path of `render_hw_cursor_buffer` fills an ARGB32 surface: `paint_cursor_cpu` samples the texture bilinearly through the matrix and writes the sample unblended (the SOURCE operator), with transparent pixels outside the texture.
// The idle, input capture and pointer gestures protocols are reached with `try_pin`: the compositor creates them before input arrives, but unit test fixtures create only the protocols they test.

use std::cell::Cell;

use hyperwm_backend::allocator::allocator::AllocatorType;
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::backend::BACKEND_CAPABILITY_POINTER;
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::output::output::{IOutput, ScheduleFrameReason};
use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::config::shared::actions::config_actions::{self, TogglableAction};
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::wl_surface::WlSurface;
use crate::devices::i_hid::{HidType, IHID};
use crate::devices::i_pointer::IPointer;
use crate::devices::i_touch::ITouch;
use crate::devices::tablet::Tablet;
use crate::event::event_bus;
use crate::helpers::math::math::{invert_transform_wl, map_normalized_to_box, transform_from_wl};
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::pointer::pointer_transformer::PointerTransformer;
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

/// An affine matrix: `x' = xx * x + xy * y + x0`, `y' = yx * x + yy * y + y0`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CairoMatrix {
    pub xx: f64,
    pub yx: f64,
    pub xy: f64,
    pub yy: f64,
    pub x0: f64,
    pub y0: f64,
}

impl CairoMatrix {
    pub fn init(xx: f64, yx: f64, xy: f64, yy: f64, x0: f64, y0: f64) -> CairoMatrix {
        CairoMatrix {
            xx,
            yx,
            xy,
            yy,
            x0,
            y0,
        }
    }

    pub fn transform_point(&self, point: Vector2D) -> Vector2D {
        Vector2D::new(
            self.xx * point.x + self.xy * point.y + self.x0,
            self.yx * point.x + self.yy * point.y + self.y0,
        )
    }
}

/// The cursor image data.
#[derive(Clone)]
pub struct CursorImageData {
    pub p_buffer: Sp<dyn IBuffer>,
    pub buffer_tex: Sp<dyn ITexture>,

    /// logical
    pub hotspot: Vector2D,
    /// pixels
    pub size: Vector2D,
    pub scale: f32,
}

impl Default for CursorImageData {
    fn default() -> Self {
        CursorImageData {
            p_buffer: Sp::null(),
            buffer_tex: Sp::null(),
            hotspot: Vector2D::default(),
            size: Vector2D::default(),
            scale: 1.0,
        }
    }
}

impl CursorImageData {
    pub fn logical_size(&self) -> Vector2D {
        self.size / f64::from(self.scale)
    }

    pub fn logical_box(&self, pointer_pos: &Vector2D) -> CBox {
        CBox::from_pos_size(*pointer_pos - self.hotspot, self.logical_size())
    }

    pub fn output_size(&self, output_scale: f32) -> Vector2D {
        (self.logical_size() * f64::from(output_scale)).round()
    }

    pub fn plane_size(&self, output_scale: f32, transform: wayland::WlOutputTransform) -> Vector2D {
        let size = self.output_size(output_scale);
        if transform.0 % 2 == 1 {
            Vector2D::new(size.y, size.x)
        } else {
            size
        }
    }

    pub fn plane_hotspot(
        &self,
        output_scale: f32,
        transform: wayland::WlOutputTransform,
        plane_size: &Vector2D,
    ) -> Vector2D {
        let size = if transform.0 % 2 == 1 {
            Vector2D::new(plane_size.y, plane_size.x)
        } else {
            *plane_size
        };
        CBox::from_pos_size(
            self.hotspot * f64::from(output_scale),
            Vector2D::new(0.0, 0.0),
        )
        .transform(
            transform_from_wl(invert_transform_wl(transform)),
            size.x,
            size.y,
        )
        .pos()
    }

    pub fn cairo_matrix(
        &self,
        texture_size: &Vector2D,
        output_scale: f32,
        transform: wayland::WlOutputTransform,
        plane_size: &Vector2D,
    ) -> CairoMatrix {
        let scale = *texture_size / self.output_size(output_scale);
        let (sx, sy) = (scale.x, scale.y);
        let (bw, bh) = (plane_size.x, plane_size.y);

        // Cairo maps plane coordinates back to the source. Match the GL projection,
        // including its rounded destination and the padding of a non-square plane.
        match transform {
            wayland::WlOutputTransform::_90 => CairoMatrix::init(0.0, sy, -sx, 0.0, sx * bh, 0.0),
            wayland::WlOutputTransform::_180 => {
                CairoMatrix::init(-sx, 0.0, 0.0, -sy, sx * bw, sy * bh)
            }
            wayland::WlOutputTransform::_270 => CairoMatrix::init(0.0, -sy, sx, 0.0, 0.0, sy * bw),
            wayland::WlOutputTransform::FLIPPED => {
                CairoMatrix::init(-sx, 0.0, 0.0, sy, sx * bw, 0.0)
            }
            wayland::WlOutputTransform::FLIPPED_90 => CairoMatrix::init(0.0, sy, sx, 0.0, 0.0, 0.0),
            wayland::WlOutputTransform::FLIPPED_180 => {
                CairoMatrix::init(sx, 0.0, 0.0, -sy, 0.0, sy * bh)
            }
            wayland::WlOutputTransform::FLIPPED_270 => {
                CairoMatrix::init(0.0, -sy, -sx, 0.0, sx * bh, sy * bw)
            }
            // WL_OUTPUT_TRANSFORM_NORMAL and default
            _ => CairoMatrix::init(sx, 0.0, 0.0, sy, 0.0, 0.0),
        }
    }
}

/// The cursor image.
#[derive(Default)]
pub struct CursorImage {
    pub data: CursorImageData,
    pub surface: Wp<WlSurface>,
    pub destroy_surface: ListenerHandle,
    pub commit_surface: ListenerHandle,
}

impl std::ops::Deref for CursorImage {
    type Target = CursorImageData;
    fn deref(&self) -> &CursorImageData {
        &self.data
    }
}

impl std::ops::DerefMut for CursorImage {
    fn deref_mut(&mut self) -> &mut CursorImageData {
        &mut self.data
    }
}

/// The pointer manager events.
#[derive(Default)]
pub struct PointerManagerEvents {
    pub cursor_changed: SignalT<()>,
}

/// The pointer listener.
#[derive(Default)]
struct PointerListener {
    destroy: ListenerHandle,
    motion: ListenerHandle,
    motion_absolute: ListenerHandle,
    button: ListenerHandle,
    axis: ListenerHandle,
    frame: ListenerHandle,

    swipe_begin: ListenerHandle,
    swipe_end: ListenerHandle,
    swipe_update: ListenerHandle,

    pinch_begin: ListenerHandle,
    pinch_end: ListenerHandle,
    pinch_update: ListenerHandle,

    hold_begin: ListenerHandle,
    hold_end: ListenerHandle,

    pointer: Wp<dyn IPointer>,
}

impl Object for PointerListener {}
hyperwm_utils::impl_castable!(PointerListener);

/// The touch listener.
#[derive(Default)]
struct TouchListener {
    destroy: ListenerHandle,
    down: ListenerHandle,
    up: ListenerHandle,
    motion: ListenerHandle,
    cancel: ListenerHandle,
    frame: ListenerHandle,

    touch: Wp<dyn ITouch>,
}

impl Object for TouchListener {}
hyperwm_utils::impl_castable!(TouchListener);

/// The tablet listener.
#[derive(Default)]
struct TabletListener {
    destroy: ListenerHandle,
    axis: ListenerHandle,
    proximity: ListenerHandle,
    tip: ListenerHandle,
    button: ListenerHandle,

    tablet: Wp<Tablet>,
}

impl Object for TabletListener {}
hyperwm_utils::impl_castable!(TabletListener);

/// The current monitor layout.
#[derive(Default)]
struct CurrentMonitorLayout {
    monitor_boxes: Vec<CBox>,
}

/// The monitor pointer state.
struct MonitorPointerState {
    monitor: MonitorWp,

    software_locks: Cell<i32>,
    hardware_failed: Cell<bool>,
    /// logical
    box_: Cell<CBox>,
    entered: Cell<bool>,
    hw_applied: Cell<bool>,
    cursor_rendered: Cell<bool>,
    initial_plane_cleared: Cell<bool>,
    sw_rendered: Cell<bool>,
    /// logical, monitor local. valid only when software rendered
    sw_rendered_box: Cell<CBox>,

    cursor_front_buffer: Mut<Sp<dyn IBuffer>>,
}

impl Object for MonitorPointerState {}
hyperwm_utils::impl_castable!(MonitorPointerState);

impl MonitorPointerState {
    fn new(m: &MonitorSp) -> MonitorPointerState {
        MonitorPointerState {
            monitor: m.downgrade(),
            software_locks: Cell::new(0),
            hardware_failed: Cell::new(false),
            box_: Cell::new(CBox::default()),
            entered: Cell::new(false),
            hw_applied: Cell::new(false),
            cursor_rendered: Cell::new(false),
            initial_plane_cleared: Cell::new(false),
            sw_rendered: Cell::new(false),
            sw_rendered_box: Cell::new(CBox::default()),
            cursor_front_buffer: Mut::new(Sp::null()),
        }
    }
}

/// The transformer mutation.
#[derive(Clone)]
struct TransformerMutation {
    transformer: Sp<PointerTransformer>,
    add: bool,
}

/// The pointer manager hooks.
#[derive(Default)]
struct PointerManagerHooks {
    monitor_added: ListenerHandle,
    monitor_layout_changed: ListenerHandle,
    monitor_pre_render: ListenerHandle,
}

/// The output's backend has a cursor plane
/// (`BACKEND_CAPABILITY_POINTER`).
fn backend_has_pointer(monitor: &MonitorSp) -> bool {
    let output = monitor.output.get();
    if output.is_null() {
        return false;
    }
    let backend = output.get_backend();
    backend.valid() && backend.capabilities() & BACKEND_CAPABILITY_POINTER != 0
}

/// Whether the renderer wants the cursor rendered; false without the renderer.
fn renderer_should_render_cursor() -> bool {
    G_RENDERER
        .try_pin()
        .is_some_and(|r| r.should_render_cursor())
}

/// renderHWCursorBuffer's cairo drawing (see the file header): a `width` x
/// The cursor drawing of the hardware cursor buffer (see the file header): a `width` x
/// with operator SOURCE from the premultiplied ARGB32 pixels `tex` (`tex_w` x
/// `tex_h`, stride `tex_w * 4`) through a bilinear pattern whose matrix maps
/// surface coordinates to texture coordinates; outside the texture the
/// pattern is transparent.
pub fn paint_cursor_cpu(
    tex: &[u8],
    tex_w: usize,
    tex_h: usize,
    width: usize,
    height: usize,
    matrix: &CairoMatrix,
) -> Vec<u8> {
    let mut out = vec![0u8; width * height * 4];
    let texel = |x: i64, y: i64, c: usize| -> f64 {
        if x < 0 || y < 0 || x as usize >= tex_w || y as usize >= tex_h {
            return 0.0;
        }
        let i = (y as usize * tex_w + x as usize) * 4 + c;
        tex.get(i).copied().unwrap_or(0) as f64
    };
    for y in 0..height {
        for x in 0..width {
            // pixel centres: cairo samples the pattern at (x + 0.5, y + 0.5)
            let p = matrix.transform_point(Vector2D::new(x as f64 + 0.5, y as f64 + 0.5));
            let (sx, sy) = (p.x - 0.5, p.y - 0.5);
            let (x0, y0) = (sx.floor(), sy.floor());
            let (fx, fy) = (sx - x0, sy - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            for c in 0..4 {
                let v = texel(x0, y0, c) * (1.0 - fx) * (1.0 - fy)
                    + texel(x0 + 1, y0, c) * fx * (1.0 - fy)
                    + texel(x0, y0 + 1, c) * (1.0 - fx) * fy
                    + texel(x0 + 1, y0 + 1, c) * fx * fy;
                out[(y * width + x) * 4 + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

/// The pointer manager.
pub struct PointerManager {
    pub events: PointerManagerEvents,

    self_: Wp<PointerManager>,

    pointer_listeners: Mut<Vec<Sp<PointerListener>>>,
    touch_listeners: Mut<Vec<Sp<TouchListener>>>,
    tablet_listeners: Mut<Vec<Sp<TabletListener>>>,

    current_monitor_layout: Mut<CurrentMonitorLayout>,

    current_cursor_image: Mut<CursorImage>,
    /// The representative lives only in `current_cursor_image`, including its texture cache.
    cursor_images: Mut<Vec<CursorImageData>>,

    pointer_pos: Cell<Vector2D>,

    monitor_states: Mut<Vec<Sp<MonitorPointerState>>>,

    transformers: Mut<Vec<Sp<PointerTransformer>>>,
    pending_transformer_mutations: Mut<Vec<TransformerMutation>>,
    transform_depth: Cell<usize>,

    hooks: Mut<PointerManagerHooks>,
}

impl Object for PointerManager {}
hyperwm_utils::impl_castable!(PointerManager);

impl PointerManager {
    pub fn new(this: &Wp<PointerManager>) -> PointerManager {
        let s = PointerManager {
            events: PointerManagerEvents::default(),
            self_: this.clone(),
            pointer_listeners: Mut::new(Vec::new()),
            touch_listeners: Mut::new(Vec::new()),
            tablet_listeners: Mut::new(Vec::new()),
            current_monitor_layout: Mut::new(CurrentMonitorLayout::default()),
            current_cursor_image: Mut::new(CursorImage::default()),
            cursor_images: Mut::new(Vec::new()),
            pointer_pos: Cell::new(Vector2D::new(0.0, 0.0)),
            monitor_states: Mut::new(Vec::new()),
            transformers: Mut::new(Vec::new()),
            pending_transformer_mutations: Mut::new(Vec::new()),
            transform_depth: Cell::new(0),
            hooks: Mut::new(PointerManagerHooks::default()),
        };

        let bus = event_bus::bus();

        let t = this.clone();
        s.hooks.borrow_mut().monitor_added = bus.events.monitor.added.listen(move |monitor| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.on_monitor_layout_change();

            let t1 = t.clone();
            monitor.events.mode_changed.listen_static(move |_| {
                let t2 = t1.clone();
                G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                    if let Some(this) = t2.try_pin() {
                        this.on_monitor_layout_change();
                    }
                });
            });
            let t1 = t.clone();
            monitor.events.disconnect.listen_static(move |_| {
                let t2 = t1.clone();
                G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                    if let Some(this) = t2.try_pin() {
                        this.on_monitor_layout_change();
                    }
                });
            });
            let t1 = t.clone();
            monitor.events.destroy.listen_static(move |_| {
                if G_COMPOSITOR
                    .try_pin()
                    .is_some_and(|c| !c.is_shutting_down.get())
                {
                    if let Some(this) = t1.try_pin() {
                        this.monitor_states
                            .erase_if(|other| other.monitor.expired());
                    }
                }
            });
        });

        let t = this.clone();
        s.hooks.borrow_mut().monitor_layout_changed =
            bus.events.monitor.layout_changed.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.on_monitor_layout_change();
                }
            });

        let t = this.clone();
        s.hooks.borrow_mut().monitor_pre_render =
            bus.events.monitor.pre_commit.listen(move |monitor| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                let state = this.state_for(monitor);
                if state.is_null() {
                    return;
                }

                state.cursor_rendered.set(false);
            });

        s
    }

    pub fn lock_software_all(&self) {
        for state in self.monitor_states.snapshot() {
            state.software_locks.set(state.software_locks.get() + 1);
        }

        self.update_cursor_backend();
    }

    pub fn unlock_software_all(&self) {
        for state in self.monitor_states.snapshot() {
            state.software_locks.set(state.software_locks.get() - 1);
        }

        self.update_cursor_backend();
    }

    pub fn lock_software_for_monitor(&self, mon: MonitorSp) {
        let state = self.state_for(&mon);
        state.software_locks.set(state.software_locks.get() + 1);

        if state.software_locks.get() == 1 {
            self.update_cursor_backend();
        }
    }

    pub fn unlock_software_for_monitor(&self, mon: MonitorSp) {
        let state = self.state_for(&mon);
        state.software_locks.set(state.software_locks.get() - 1);
        if state.software_locks.get() < 0 {
            state.software_locks.set(0);
            log!(Warn, "Unlocking SW for monitor while it's not locked");
        }

        if state.software_locks.get() == 0 {
            self.update_cursor_backend();
        }
    }

    pub fn software_locked_for(&self, mon: MonitorSp) -> bool {
        let state = self.state_for(&mon);
        state.software_locks.get() > 0
            || (state.hardware_failed.get() && self.has_cursor() && renderer_should_render_cursor())
    }

    /// Whether it has visible hw cursor.
    pub fn has_visible_hw_cursor(&self, monitor: MonitorSp) -> bool {
        let state = self.state_for(&monitor);
        state.software_locks.get() == 0
            && !state.hardware_failed.get()
            && self.has_cursor()
            && renderer_should_render_cursor()
    }

    pub fn position(&self) -> Vector2D {
        if self.transformers.is_empty() {
            return self.pointer_pos.get();
        }

        let mut position = self.pointer_pos.get();

        self.transform_depth.set(self.transform_depth.get() + 1);
        let _guard = hyperwm_utils::utils::scope_guard::ScopeGuard::new({
            let t = self.self_.clone();
            move || {
                if let Some(this) = t.try_pin() {
                    this.transform_depth.set(this.transform_depth.get() - 1);
                    if this.transform_depth.get() == 0 {
                        this.apply_pending_transformer_mutations();
                    }
                }
            }
        });

        for transformer in self.transformers.snapshot() {
            position = transformer.transform(position);
        }

        position
    }

    pub fn untransformed_position(&self) -> Vector2D {
        self.pointer_pos.get()
    }

    pub fn hotspot(&self) -> Vector2D {
        self.current_cursor_image.borrow().hotspot
    }

    /// Whether it has cursor.
    fn has_cursor(&self) -> bool {
        let image = self.current_cursor_image.borrow();
        image.p_buffer.valid() || image.surface.valid()
    }

    /// Finds the pointer state of a monitor, creating it if it has none.
    fn state_for(&self, mon: &MonitorSp) -> Sp<MonitorPointerState> {
        if let Some(state) = self.monitor_states.find(|other| other.monitor == *mon) {
            return state;
        }
        let state = make_shared(MonitorPointerState::new(mon));
        self.monitor_states.push(state.clone());
        state
    }

    /// Sets the cursor buffer.
    pub fn set_cursor_buffer(&self, buf: Sp<dyn IBuffer>, hotspot: &Vector2D, scale: f32) {
        self.damage_if_software();
        let same = {
            let image = self.current_cursor_image.borrow();
            self.cursor_images.is_empty() && !image.surface.valid() && buf == image.p_buffer
        };
        if same {
            let changed = {
                let image = self.current_cursor_image.borrow();
                *hotspot != image.hotspot || scale != image.scale
            };
            if changed {
                {
                    let mut image = self.current_cursor_image.borrow_mut();
                    image.hotspot = *hotspot;
                    image.scale = scale;
                }
                self.recheck_entered_outputs();
                self.update_cursor_backend();
                self.damage_if_software();
                self.events.cursor_changed.emit(());
            }

            return;
        }

        let texture = {
            let image = self.current_cursor_image.borrow();
            if buf == image.p_buffer {
                image.buffer_tex.clone()
            } else {
                Sp::null()
            }
        };
        self.reset_cursor_image(false);

        if buf.valid() {
            let mut image = self.current_cursor_image.borrow_mut();
            image.size = buf.buffer_base().size.get();
            image.p_buffer = buf;
            image.buffer_tex = texture;
        }

        {
            let mut image = self.current_cursor_image.borrow_mut();
            image.hotspot = *hotspot;
            image.scale = scale;
        }

        self.recheck_entered_outputs();
        self.update_cursor_backend();
        self.damage_if_software();
        self.events.cursor_changed.emit(());
    }

    /// Sets the cursor buffers: one image per output scale; the highest
    /// scale is the representative for monitor-independent APIs.
    pub fn set_cursor_buffers(&self, images: &[CursorImageData]) {
        let mut pending = images.to_vec();
        for image in pending.iter_mut() {
            {
                let current = self.current_cursor_image.borrow();
                if image.p_buffer == current.p_buffer && current.buffer_tex.valid() {
                    image.buffer_tex = current.buffer_tex.clone();
                    continue;
                }
            }

            let old = self
                .cursor_images
                .find(|old| old.p_buffer == image.p_buffer && old.buffer_tex.valid());
            if let Some(old) = old {
                image.buffer_tex = old.buffer_tex;
            }
        }

        self.damage_if_software();

        if self.current_cursor_image.borrow().surface.valid() {
            self.reset_cursor_image(false);
        }

        let mut representative = CursorImageData::default();
        if !pending.is_empty() {
            // the first of the largest scale
            let mut best = 0;
            for (i, image) in pending.iter().enumerate() {
                if pending[best].scale < image.scale {
                    best = i;
                }
            }
            representative = pending.remove(best);
        }

        let old_data = std::mem::replace(
            &mut self.current_cursor_image.borrow_mut().data,
            representative,
        );
        drop(old_data);
        let old_images = self.cursor_images.replace(pending);
        drop(old_images);

        self.recheck_entered_outputs();
        self.update_cursor_backend();
        self.damage_if_software();
        self.events.cursor_changed.emit(());
    }

    /// Sets the cursor surface.
    pub fn set_cursor_surface(&self, surf: Sp<WlSurface>, hotspot: Vector2D) {
        self.damage_if_software();

        let surf_scale = |surf: &Sp<WlSurface>| -> f32 {
            if surf.valid() && surf.resource().valid() {
                surf.resource().current.borrow().scale as f32
            } else {
                1.0
            }
        };

        let same = {
            let image = self.current_cursor_image.borrow();
            self.cursor_images.is_empty() && !image.p_buffer.valid() && surf == image.surface
        };
        if same {
            let changed = {
                let image = self.current_cursor_image.borrow();
                hotspot != image.hotspot || surf_scale(&surf) != image.scale
            };
            if changed {
                {
                    let mut image = self.current_cursor_image.borrow_mut();
                    image.hotspot = hotspot;
                    image.scale = surf_scale(&surf);
                }
                self.recheck_entered_outputs();
                self.update_cursor_backend();
                self.damage_if_software();
                self.events.cursor_changed.emit(());
            }

            return;
        }

        self.reset_cursor_image(false);

        if surf.valid() {
            {
                let mut image = self.current_cursor_image.borrow_mut();
                image.surface = surf.downgrade();
                image.scale = surf.resource().current.borrow().scale as f32;
            }

            surf.resource().pending.borrow_mut().updated.cursor = true;

            surf.resource().map();

            let t = self.self_.clone();
            let destroy = surf.events.destroy.listen(move |_| {
                if let Some(this) = t.try_pin() {
                    this.reset_cursor_image(true);
                }
            });
            let t = self.self_.clone();
            let commit = surf.resource().events.commit.listen(move |_| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                this.damage_if_software();
                let surface = this.current_cursor_image.borrow().surface.clone();
                let resource = surface.pin().resource();
                let (size, scale) = {
                    let current = resource.current.borrow();
                    let size = if current.texture.valid() {
                        current.buffer_size
                    } else {
                        Vector2D::default()
                    };
                    let scale = if surface.valid() {
                        current.scale as f32
                    } else {
                        1.0
                    };
                    (size, scale)
                };
                {
                    let mut image = this.current_cursor_image.borrow_mut();
                    image.size = size;
                    image.scale = scale;
                }
                this.recheck_entered_outputs();
                this.update_cursor_backend();
                this.damage_if_software();
                this.events.cursor_changed.emit(());
            });
            {
                let mut image = self.current_cursor_image.borrow_mut();
                image.destroy_surface = destroy;
                image.commit_surface = commit;
            }

            let (has_texture, buffer_size) = {
                let resource = surf.resource();
                let current = resource.current.borrow();
                (current.texture.valid(), current.buffer_size)
            };
            if has_texture {
                self.current_cursor_image.borrow_mut().size = buffer_size;
                surf.resource().frame(&steady_now());
            }
        }

        self.current_cursor_image.borrow_mut().hotspot = hotspot;

        self.recheck_entered_outputs();
        self.update_cursor_backend();
        self.damage_if_software();
        self.events.cursor_changed.emit(());
    }

    pub fn recheck_entered_outputs(&self) {
        for monitor in monitor_state().monitors() {
            let s = self.state_for(&monitor);
            s.box_
                .set(self.get_cursor_box_logical_for_monitor(&monitor));

            if monitor.is_mirror() || !monitor.enabled.get() {
                continue;
            }

            let overlaps = self.has_cursor()
                && s.box_.get().overlaps(&CBox::from_pos_size(
                    Vector2D::default(),
                    monitor.size.get(),
                ));

            let surface = self.current_cursor_image.borrow().surface.clone();
            if !s.entered.get() && overlaps {
                s.entered.set(true);

                if !surface.valid() {
                    continue;
                }

                surface.pin().resource().enter(s.monitor.lock());
                surface.pin().send_scale(s.monitor.pin().scale.get());
            } else if s.entered.get() && !overlaps {
                s.entered.set(false);

                // if we are using hw cursors, prevent
                // the cursor from being stuck at the last point.
                if !s.hardware_failed.get() && backend_has_pointer(&s.monitor.lock()) {
                    self.set_hw_cursor_buffer(&s, Sp::null());
                }

                if !surface.valid() {
                    continue;
                }

                surface.pin().resource().leave(s.monitor.lock());
            }
        }
    }

    pub fn reset_cursor_image(&self, apply: bool) {
        self.damage_if_software();
        self.cursor_images.clear();

        let (surface, has_buffer) = {
            let image = self.current_cursor_image.borrow();
            (image.surface.clone(), image.p_buffer.valid())
        };
        if surface.valid() {
            for m in monitor_state().monitors() {
                surface.pin().resource().leave(m);
            }

            surface.pin().resource().unmap();

            let old = {
                let mut image = self.current_cursor_image.borrow_mut();
                (
                    std::mem::take(&mut image.destroy_surface),
                    std::mem::take(&mut image.commit_surface),
                    std::mem::take(&mut image.surface),
                )
            };
            drop(old);
        } else if has_buffer {
            let old = std::mem::take(&mut self.current_cursor_image.borrow_mut().p_buffer);
            drop(old);
        }

        if self.current_cursor_image.borrow().buffer_tex.valid() {
            let old = std::mem::take(&mut self.current_cursor_image.borrow_mut().buffer_tex);
            drop(old);
        }

        {
            let mut image = self.current_cursor_image.borrow_mut();
            image.scale = 1.0;
            image.hotspot = Vector2D::new(0.0, 0.0);
            image.size = Vector2D::default();
        }

        for s in self.monitor_states.snapshot() {
            let Some(monitor) = s.monitor.try_pin() else {
                continue;
            };
            if s.monitor.expired() || monitor.is_mirror() || !monitor.enabled.get() {
                continue;
            }

            s.entered.set(false);
            s.box_
                .set(self.get_cursor_box_logical_for_monitor(&s.monitor.lock()));
        }

        if !apply {
            return;
        }

        for ms in self.monitor_states.snapshot() {
            let monitor = ms.monitor.lock();
            if monitor.is_null() || !monitor.enabled.get() || !monitor.dpms_status.get() {
                log!(
                    Trace,
                    "Not updating hw cursors: disabled / dpms off display"
                );
                continue;
            }

            if ms.cursor_front_buffer.borrow().valid() {
                if backend_has_pointer(&monitor) {
                    monitor
                        .output
                        .get()
                        .set_cursor(Sp::null(), &Vector2D::default());
                }
                ms.cursor_front_buffer.reset();
            }
        }

        self.events.cursor_changed.emit(());
    }

    fn update_cursor_backend(&self) {
        let damage_software_leftover = |state: &Sp<MonitorPointerState>, m: &MonitorSp| {
            if !state.sw_rendered.get() {
                return;
            }

            state.sw_rendered.set(false);
            let mut b = state.sw_rendered_box.get().copy();
            b.expand(4.0).scale(f64::from(m.scale.get())).round();
            m.add_damage_box(&b);
        };

        for m in monitor_state().monitors() {
            let state = self.state_for(&m);
            state.box_.set(self.get_cursor_box_logical_for_monitor(&m));

            if !m.enabled.get() || !m.dpms_status.get() {
                log!(
                    Trace,
                    "Not updating hw cursors: disabled / dpms off display"
                );
                continue;
            }

            let crosses = self.has_cursor()
                && !state
                    .box_
                    .get()
                    .intersection(&CBox::from_pos_size(Vector2D::default(), m.size.get()))
                    .empty();

            // previous display manager might have left a cursor on the plane.
            // so clear the plane once, even if we never have set it ourselves.
            if !state.initial_plane_cleared.get() {
                let cleared = state.cursor_front_buffer.borrow().valid()
                    || !backend_has_pointer(&m)
                    || self.set_hw_cursor_buffer(&state, Sp::null());
                state.initial_plane_cleared.set(cleared);
            }

            if !crosses {
                if state.cursor_front_buffer.borrow().valid() {
                    self.set_hw_cursor_buffer(&state, Sp::null());
                }

                damage_software_leftover(&state, &m);
                continue;
            }

            if state.software_locks.get() > 0
                || m.should_use_software_cursors()
                || !self.attempt_hardware_cursor(&state)
            {
                log!(
                    Trace,
                    "Output {} rejected hardware cursors, falling back to sw",
                    m.name.get()
                );
                state.hardware_failed.set(true);

                if state.hw_applied.get() {
                    self.set_hw_cursor_buffer(&state, Sp::null());
                }

                state.hw_applied.set(false);
                continue;
            }

            state.hardware_failed.set(false);
        }
    }

    fn on_cursor_moved(&self) {
        if !self.has_cursor() {
            return;
        }

        let mut recalc = false;

        for m in monitor_state().monitors() {
            let state = self.state_for(&m);

            state
                .box_
                .set(self.get_cursor_box_logical_for_monitor(&state.monitor.lock()));

            let crosses = !state
                .box_
                .get()
                .intersection(&CBox::from_pos_size(Vector2D::default(), m.size.get()))
                .empty();

            if !crosses && state.cursor_front_buffer.borrow().valid() {
                log!(
                    Trace,
                    "onCursorMoved for output {}: cursor left the viewport, removing it from the backend",
                    m.name.get()
                );
                self.set_hw_cursor_buffer(&state, Sp::null());
                continue;
            } else if crosses && !state.cursor_front_buffer.borrow().valid() {
                log!(
                    Trace,
                    "onCursorMoved for output {}: cursor entered the output, but no front buffer, forcing recalc",
                    m.name.get()
                );
                recalc = true;
            }

            if !state.entered.get() {
                continue;
            }

            let _x = hyperwm_utils::utils::scope_guard::ScopeGuard::new({
                let m = m.clone();
                move || m.on_cursor_moved_on_monitor()
            });

            if state.hardware_failed.get() {
                continue;
            }

            let cursorpos = self.get_cursor_pos_for_monitor(&m);
            m.output
                .get()
                .move_cursor(&cursorpos, m.should_skip_schedule_frame_on_mouse_event());

            state.monitor.pin().scanout_needs_cursor_update.set(true);
        }

        if recalc {
            self.update_cursor_backend();
        }
    }

    /// Tries to put the cursor on the monitor's hardware cursor plane; returns whether it did.
    fn attempt_hardware_cursor(&self, state: &Sp<MonitorPointerState>) -> bool {
        let monitor = state.monitor.lock();
        let output = monitor.output.get();

        if !backend_has_pointer(&monitor) {
            return false;
        }

        let cursorpos = self.get_cursor_pos_for_monitor(&monitor);
        output.move_cursor(
            &cursorpos,
            monitor.should_skip_schedule_frame_on_mouse_event(),
        );

        let index = self.cursor_image_for_monitor(&monitor);
        let texture = self.cursor_texture_for(index);

        if texture.is_null() {
            log!(Trace, "[pointer] no texture for hw cursor -> hiding");
            self.set_hw_cursor_buffer(state, Sp::null());
            return true;
        }

        let buffer = self.render_hw_cursor_buffer(state, texture);

        if buffer.is_null() {
            log!(Trace, "[pointer] hw cursor failed rendering");
            self.set_hw_cursor_buffer(state, Sp::null());
            return false;
        }

        let success = self.set_hw_cursor_buffer(state, buffer);

        if !success {
            log!(Trace, "[pointer] hw cursor failed applying, hiding");
            self.set_hw_cursor_buffer(state, Sp::null());
            return false;
        } else {
            state.hw_applied.set(true);
        }

        success
    }

    /// Sets the hw cursor buffer.
    fn set_hw_cursor_buffer(&self, state: &Sp<MonitorPointerState>, buf: Sp<dyn IBuffer>) -> bool {
        let monitor = state.monitor.lock();
        if !backend_has_pointer(&monitor) {
            return false;
        }

        let hotspot = self.transformed_hotspot(&monitor);

        log!(
            Trace,
            "[pointer] hw transformed hotspot for {}: {}",
            monitor.name.get(),
            hotspot
        );

        if !monitor.output.get().set_cursor(buf.clone(), &hotspot) {
            return false;
        }

        state.cursor_front_buffer.set(buf);

        if !monitor.should_skip_schedule_frame_on_mouse_event() {
            monitor.schedule_frame_reason(ScheduleFrameReason::CursorShape);
        }

        monitor.scanout_needs_cursor_update.set(true);

        true
    }

    /// Renders the cursor texture into a hardware cursor buffer.
    fn render_hw_cursor_buffer(
        &self,
        state: &Sp<MonitorPointerState>,
        texture: Sp<dyn ITexture>,
    ) -> Sp<dyn IBuffer> {
        let Some(renderer) = G_RENDERER.try_pin() else {
            // no renderer (tests that create none): no cursor buffer.
            return Sp::null();
        };
        if renderer.context_active() {
            return Sp::null();
        }

        let monitor = state.monitor.lock();
        let mut max_size = monitor.output.get().cursor_plane_size();
        let image = self.image_for(self.cursor_image_for_monitor(&monitor));
        let cursor_size = image.plane_size(monitor.scale.get(), monitor.transform.get());

        let pcpubuffer = ConfigValue::<Integer>::new("cursor:use_cpu_buffer");

        let should_use_cpu_buffer =
            pcpubuffer.get() == 1 || (pcpubuffer.get() != 0 && renderer.is_nvidia());

        if max_size == Vector2D::default() || cursor_size.x <= 0.0 || cursor_size.y <= 0.0 {
            log!(
                Trace,
                "hardware cursor has zero max size {}, current {}",
                max_size,
                cursor_size
            );
            return Sp::null();
        }

        if max_size != Vector2D::new(-1.0, -1.0) {
            if cursor_size.x > max_size.x || cursor_size.y > max_size.y {
                log!(
                    Trace,
                    "hardware cursor too big! {} > {}",
                    cursor_size,
                    max_size
                );
                return Sp::null();
            }
        } else {
            max_size = cursor_size;
        }

        let swapchain = monitor.cursor_swapchain.get();
        let allocator_is_gbm =
            |sc: &Sp<Swapchain>| sc.get_allocator().type_() == AllocatorType::Gbm;
        if swapchain.is_null()
            || max_size != swapchain.current_options().size
            || should_use_cpu_buffer != !allocator_is_gbm(&swapchain)
        {
            if swapchain.is_null() || should_use_cpu_buffer != !allocator_is_gbm(&swapchain) {
                let output = monitor.output.get();
                let mut allocator = output.get_backend().preferred_allocator();
                if should_use_cpu_buffer {
                    for a in output.get_backend().get_allocators() {
                        if a.type_() == AllocatorType::DrmDumb {
                            allocator = a;
                            break;
                        }
                    }
                }

                let backend = output.get_backend();
                let primary = backend.get_primary();
                monitor.cursor_swapchain.set(Swapchain::create(
                    allocator,
                    if primary.valid() {
                        primary.lock()
                    } else {
                        backend
                    },
                ));
            }

            let swapchain = monitor.cursor_swapchain.get();
            let mut options = swapchain.current_options();
            options.size = max_size;
            options.length = 2;
            options.scanout = true;
            options.cursor = true;
            options.multigpu = monitor.is_multi_gpu();
            // We do not set the format (unless shm). If it's unset (DRM_FORMAT_INVALID) then the swapchain will pick for us,
            // but if it's set, we don't wanna change it.
            if should_use_cpu_buffer {
                options.format = DRM_FORMAT_ARGB8888;
            }

            if !swapchain.reconfigure(&options) {
                log!(Trace, "Failed to reconfigure cursor swapchain");
                return Sp::null();
            }
        }

        // if we already rendered the cursor, revert the swapchain to avoid rendering the cursor over
        // the current front buffer
        // this flag will be reset in the pre-render hook, so when we commit this buffer to KMS
        if state.cursor_rendered.get() {
            monitor.cursor_swapchain.get().rollback();
        }

        state.cursor_rendered.set(true);

        let buf = monitor.cursor_swapchain.get().next(None);
        if buf.is_null() {
            log!(
                Trace,
                "Failed to acquire a buffer from the cursor swapchain"
            );
            return Sp::null();
        }

        if should_use_cpu_buffer {
            // get the texture data if available.
            let mut tex_data = texture.data_copy();
            if tex_data.is_empty() {
                let surface = self.current_cursor_image.borrow().surface.clone();
                let resource = match surface.try_pin() {
                    Some(surface) => surface.resource(),
                    None => Sp::null(),
                };
                if resource.valid()
                    && resource.role.pin().role()
                        == crate::protocols::types::surface_role::SurfaceRole::Cursor
                {
                    let mut flip_rb = false;

                    let current_tex = resource.current.borrow().texture.clone();
                    if current_tex.valid() {
                        let base = current_tex.texture_base();
                        log!(
                            Trace,
                            "Cursor CPU surface: format {}, expecting AR24",
                            crate::helpers::format::drm_format_name(base.drm_format.get())
                        );
                        if base.drm_format.get() == 0 {
                            base.drm_format.set(DRM_FORMAT_ARGB8888); // FIXME assumes DRM_FORMAT_ARGB8888
                        }
                        if base.drm_format.get() == hyperwm_drm::DRM_FORMAT_ABGR8888 {
                            log!(
                                Trace,
                                "Cursor CPU surface format AB24, will flip. WARNING: this will break on big endian!"
                            );
                            flip_rb = true;
                        } else if base.drm_format.get() != DRM_FORMAT_ARGB8888 {
                            log!(
                                Trace,
                                "Cursor CPU surface format rejected, falling back to sw"
                            );
                            return Sp::null();
                        }
                    }

                    let tex_size = texture.texture_base().size.get();
                    crate::protocols::core::seat::CursorSurfaceRole::cursor_pixel_data(
                        &resource,
                        |shm_buffer| {
                            if !shm_buffer.is_empty() {
                                tex_data = shm_buffer.clone();
                            } else {
                                tex_data = vec![0u8; (tex_size.x * 4.0 * tex_size.y) as usize];
                            }

                            if flip_rb {
                                for i in (0..shm_buffer.len()).step_by(4) {
                                    shm_buffer.swap(i, i + 2); // little-endian!!!!!!
                                }
                            }
                        },
                    );
                } else {
                    log!(Trace, "Cannot use dumb copy on dmabuf cursor buffers");
                    return Sp::null();
                }
            }

            // then, we just yeet it into the dumb buffer

            let dmabuf = buf.dmabuf();
            let (data, _fmt, size) = buf.begin_data_ptr(0);

            let tex_size = texture.texture_base().size.get();
            let matrix_pre = image.cairo_matrix(
                &tex_size,
                monitor.scale.get(),
                monitor.transform.get(),
                &dmabuf.size,
            );
            let pixels = paint_cursor_cpu(
                &tex_data,
                tex_size.x as usize,
                tex_size.y as usize,
                dmabuf.size.x as usize,
                dmabuf.size.y as usize,
                &matrix_pre,
            );

            if !data.is_null() {
                let len = pixels.len().min(size);
                // SAFETY: the buffer's mapping holds `size` bytes while the data pointer is begun.
                unsafe { std::ptr::copy_nonoverlapping(pixels.as_ptr(), data, len) };
            }

            buf.end_data_ptr();

            return buf;
        }

        let rbo = renderer.get_or_create_renderbuffer(
            buf.clone(),
            monitor.cursor_swapchain.get().current_options().format,
        );
        if !rbo.valid() {
            let attrs = buf.dmabuf();
            log!(
                Trace,
                "Failed to create cursor RB with format {}, mod {}",
                attrs.format,
                attrs.modifier
            );
            return Sp::null();
        }

        // the cursor plane is blended after the FB is encoded into the output's colour space,
        // so tag it - otherwise a raw sRGB cursor gets reinterpreted there, blinding on PQ
        let fb = rbo.get_fb();
        fb.set_image_description(monitor.image_description.get());

        let mut damage_region =
            Region::from_box(&CBox::new(0.0, 0.0, i32::MAX as f64, i32::MAX as f64));
        if !renderer.begin_full_fake_render(&monitor, &mut damage_region, fb.clone()) {
            return Sp::null();
        }
        struct Cleanup<'a> {
            renderer: &'a crate::render::renderer::Renderer,
            finishing: bool,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                if !self.finishing {
                    self.renderer.abort_render();
                }
            }
        }
        let mut cleanup = Cleanup {
            renderer: &renderer,
            finishing: false,
        };
        let ctx = renderer.context();
        ctx.data.borrow_mut().fb_size = fb.framebuffer_base().size.get();
        renderer.set_projection_type(ctx, crate::render::types::RenderProjectionType::Fb);
        ctx.data.borrow_mut().transform_damage = true;
        renderer.start_render_pass(ctx);
        renderer.draw_clear(
            ctx,
            &crate::render::pass::clear_pass_element::ClearData {
                color: crate::helpers::color::ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );

        let xbox = CBox::from_pos_size(Vector2D::default(), image.output_size(monitor.scale.get()));
        log!(
            Trace,
            "[pointer] monitor: {}, size: {}, hw buf: {}, scale: {:.2}, monscale: {:.2}, xbox: {}",
            monitor.name.get(),
            image.size,
            cursor_size,
            image.scale,
            monitor.scale.get(),
            xbox.size()
        );

        renderer.draw_tex(
            ctx,
            &crate::render::pass::tex_pass_element::TexRenderData {
                tex: texture,
                box_: xbox,
                ..Default::default()
            },
            &damage_region,
        );

        cleanup.finishing = true;
        renderer.end_render(None);

        buf
    }

    /// Adds the cursor of `monitor` to the render pass as a texture element
    /// when it is drawn in software or for a capture (`screencopy`);
    /// `override_pos` replaces the cursor position. The monitor's own frame
    /// (`screencopy` false) adds it as a deferred element, drawn after the
    /// frame's copy for screen sharing and mirrored outputs.
    pub fn render_software_cursors_for(
        &self,
        monitor: MonitorSp,
        now: &SteadyTp,
        damage: &mut Region,
        override_pos: Option<Vector2D>,
        screencopy: bool,
        force_render: bool,
    ) {
        let _ = damage;
        if !self.has_cursor() {
            return;
        }

        let block_surface_feedback = G_RENDERER
            .try_pin()
            .is_some_and(|r| r.context().block_surface_feedback.get());

        let state = self.state_for(&monitor);
        let surface = self.current_cursor_image.borrow().surface.clone();

        if !state.hardware_failed.get() && state.software_locks.get() == 0 && !screencopy {
            if surface.valid() && !block_surface_feedback {
                surface.pin().resource().frame(now);
            }
            return;
        }

        // HyperWM: the monitor's frame draws the software cursor after the copy that
        // screen sharing reads (`Renderer::draw_deferred_elements`), so the copy holds no
        // cursor and a capture asked for the cursor draws it here, also with software cursors
        // (`force_render` only matters to upstream's copy, which held the cursor).
        let _ = force_render;

        let index = self.cursor_image_for_monitor(&monitor);
        let image = self.image_for(index);
        let mut box_ = match override_pos {
            Some(pos) => image.logical_box(&pos),
            None => state.box_.get().copy(),
        };

        if box_
            .intersection(&CBox::from_pos_size(
                Vector2D::default(),
                monitor.size.get(),
            ))
            .empty()
        {
            return;
        }

        let texture = self.cursor_texture_for(index);
        if texture.is_null() {
            return;
        }

        let logical_box = box_.copy();

        box_.scale(f64::from(monitor.scale.get()));
        box_.x = box_.x.round();
        box_.y = box_.y.round();

        let mut data = crate::render::pass::tex_pass_element::TexRenderData {
            tex: texture,
            ..Default::default()
        };
        data.box_ = *box_.round();

        if let Some(renderer) = G_RENDERER.try_pin() {
            let element = hyperwm_utils::upcast!(
                hyperwm_utils::memory::make_unique(
                    crate::render::pass::tex_pass_element::TexPassElement::new(data)
                ),
                dyn crate::render::pass::pass_element::IPassElement
            );
            if screencopy {
                crate::render::renderer::Renderer::add_pass_element(renderer.context(), element);
            } else {
                // the monitor's own frame: after the copy for screen sharing
                crate::render::renderer::Renderer::add_deferred_pass_element(
                    renderer.context(),
                    element,
                );
            }
        }

        // to erase the leftover in the cursor backend update
        if !screencopy {
            state.sw_rendered.set(true);
            state.sw_rendered_box.set(logical_box);
        }

        if surface.valid() && !block_surface_feedback {
            surface.pin().resource().frame(now);
        }
    }

    /// HyperWM: adds the software cursor of `mirrored` to the pass of
    /// `monitor`, the output that mirrors it: the mirror copy of `mirrored`
    /// holds no cursor (the monitor's frame draws it after the copy), so a
    /// mirroring output draws it itself, scaled with the mirrored picture
    /// (`Renderer::render_mirrored` places that picture at `picture_box`).
    /// Nothing is added while `mirrored` shows its cursor on a cursor plane.
    pub fn render_mirrored_software_cursor(&self, mirrored: MonitorSp, picture_box: &CBox) {
        if !self.has_cursor() {
            return;
        }

        let state = self.state_for(&mirrored);
        if !state.hardware_failed.get() && state.software_locks.get() == 0 {
            return;
        }

        let index = self.cursor_image_for_monitor(&mirrored);
        let image = self.image_for(index);
        let mut box_ = state.box_.get().copy();
        if box_
            .intersection(&CBox::from_pos_size(
                Vector2D::default(),
                mirrored.size.get(),
            ))
            .empty()
        {
            return;
        }

        let texture = self.cursor_texture_for(index);
        if texture.is_null() {
            return;
        }
        let _ = image;

        // logical box on the mirrored output -> its pixels -> the picture on this output
        let mirrored_pixels = mirrored.transformed_size.get();
        let ratio = picture_box.w / mirrored_pixels.x;
        box_.scale(f64::from(mirrored.scale.get()));
        box_.x = box_.x.round() * ratio + picture_box.x;
        box_.y = box_.y.round() * ratio + picture_box.y;
        box_.w *= ratio;
        box_.h *= ratio;

        let mut data = crate::render::pass::tex_pass_element::TexRenderData {
            tex: texture,
            ..Default::default()
        };
        data.box_ = *box_.round();

        if let Some(renderer) = G_RENDERER.try_pin() {
            crate::render::renderer::Renderer::add_pass_element(
                renderer.context(),
                hyperwm_utils::upcast!(
                    hyperwm_utils::memory::make_unique(
                        crate::render::pass::tex_pass_element::TexPassElement::new(data)
                    ),
                    dyn crate::render::pass::pass_element::IPassElement
                ),
            );
        }
    }

    /// The cursor position on `monitor` in device coordinates.
    /// Is NOT offset by the hotspot, relies on set_cursor with hotspot.
    fn get_cursor_pos_for_monitor(&self, monitor: &MonitorSp) -> Vector2D {
        let scale = f64::from(monitor.scale.get());
        let transformed = monitor.transformed_size.get();
        CBox::from_pos_size(
            self.pointer_pos.get() - monitor.position.get(),
            Vector2D::new(0.0, 0.0),
        )
        .transform(
            transform_from_wl(invert_transform_wl(monitor.transform.get())),
            transformed.x / scale,
            transformed.y / scale,
        )
        .pos()
            * scale
    }

    /// The hotspot of the cursor image on the hardware cursor plane (private).
    fn transformed_hotspot(&self, monitor: &MonitorSp) -> Vector2D {
        let swapchain = monitor.cursor_swapchain.get();
        if swapchain.is_null() {
            return Vector2D::default(); // doesn't matter, we have no hw cursor, and this is only for hw cursors
        }

        self.image_for(self.cursor_image_for_monitor(monitor))
            .plane_hotspot(
                monitor.scale.get(),
                monitor.transform.get(),
                &swapchain.current_options().size,
            )
    }

    /// The cursor box in logical
    /// coordinates of the monitor.
    fn get_cursor_box_logical_for_monitor(&self, monitor: &MonitorSp) -> CBox {
        self.image_for(self.cursor_image_for_monitor(monitor))
            .logical_box(&(self.pointer_pos.get() - monitor.position.get()))
    }

    /// The cursor box in global coordinates.
    pub fn get_cursor_box_global(&self) -> CBox {
        self.current_cursor_image
            .borrow()
            .logical_box(&self.pointer_pos.get())
    }

    /// The closest valid point to a given one.
    fn closest_valid(&self, pos: &Vector2D) -> Vector2D {
        let padding = ConfigValue::<Integer>::new("cursor:hotspot_padding");

        let cursor_padding = (padding.get() as i32).clamp(0, 100);
        let cp = f64::from(cursor_padding);
        let mut hot_box = CBox::new(pos.x - cp, pos.y - cp, 2.0 * cp, 2.0 * cp);

        let boxes = self.current_monitor_layout.borrow().monitor_boxes.clone();

        //
        let inside_layout = |b: &CBox| -> bool { boxes.iter().any(|m| b.inside(m)) };

        let inside_layout_coord =
            |vec: &Vector2D| -> bool { boxes.iter().any(|m| m.contains_point(vec)) };

        let nearest_layout = |vec: &Vector2D| -> Vector2D {
            let mut leader = Vector2D::default();
            let mut distance_sq = f32::MAX;

            for b in &boxes {
                let p = b.closest_point(vec);
                let dist_sq = p.distance_sq(vec);

                if dist_sq < f64::from(distance_sq) {
                    leader = p;
                    distance_sq = dist_sq as f32;
                }
            }

            // the largest squared distance (1.33769420e+23)
            if distance_sq > 1.337_694_2e23_f32 {
                return Vector2D::new(0.0, 0.0); // ???
            }

            leader
        };

        if inside_layout(&hot_box) {
            return *pos;
        }

        let leader = nearest_layout(pos);

        hot_box.x = leader.x - cp;
        hot_box.y = leader.y - cp;

        // push the hotbox around so that it fits in the layout

        for corner in [
            Vector2D::new(cp, cp),
            Vector2D::new(-cp, -cp),
            Vector2D::new(cp, -cp),
            Vector2D::new(-cp, cp),
        ] {
            let point = hot_box.middle() + corner;
            if !inside_layout_coord(&point) {
                let delta = nearest_layout(&point) - point;
                hot_box.translate(&delta);
            }
        }

        hot_box.middle()
    }

    /// Damages the cursor if it is rendered in software.
    fn damage_if_software(&self) {
        for mw in self.monitor_states.snapshot() {
            let monitor = mw.monitor.lock();
            if monitor.is_null() || monitor.output.borrow().is_null() || monitor.is_mirror() {
                continue;
            }

            let uses_software_cursor = mw.software_locks.get() > 0
                || mw.hardware_failed.get()
                || monitor.should_use_software_cursors();
            if !uses_software_cursor {
                continue;
            }

            let mut b = self
                .image_for(self.cursor_image_for_monitor(&monitor))
                .logical_box(&self.pointer_pos.get());
            b.expand(4.0);
            let should_add_damage = !monitor.should_skip_schedule_frame_on_mouse_event()
                && b.overlaps(&monitor.logical_box());
            if !should_add_damage {
                continue;
            }

            let mut damage_box = b.copy();
            damage_box
                .translate(&(-monitor.position.get()))
                .scale(f64::from(monitor.scale.get()))
                .round();
            monitor.add_damage_box(&damage_box);
        }
    }

    /// Warps the pointer to `logical`: only clamps to the layout.
    pub fn warp_to(&self, logical: Vector2D) {
        self.damage_if_software();

        self.pointer_pos.set(self.closest_valid(&logical));

        if !input_locked() {
            self.recheck_entered_outputs();
            self.on_cursor_moved();
        }

        self.damage_if_software();
    }

    pub fn move_(&self, delta_logical: Vector2D) {
        let old_pos = self.pointer_pos.get();
        let new_pos = old_pos
            + Vector2D::new(
                if delta_logical.x.is_nan() {
                    0.0
                } else {
                    delta_logical.x
                },
                if delta_logical.y.is_nan() {
                    0.0
                } else {
                    delta_logical.y
                },
            );

        let input_capture = crate::protocols::input_capture::PROTO_INPUT_CAPTURE.try_pin();
        // no barrier starts an input capture while the session is locked (its client would get the keys typed on the lock screen; locking releases one under way, see the session lock manager).
        let session_locked = crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked());
        if !input_locked() && !session_locked {
            if let Some(input_capture) = &input_capture {
                input_capture.motion(new_pos, delta_logical);
            }
        }

        if input_capture.as_ref().is_some_and(|c| c.is_captured()) {
            return;
        }

        self.warp_to(new_pos);
    }

    /// Warps the pointer to the absolute position `abs` of `dev`, on `output` if given.
    pub fn warp_absolute(&self, mut abs: Vector2D, dev: Sp<dyn IHID>, output: Wp<dyn IOutput>) {
        if dev.is_null() || monitor_state().monitors().is_empty() {
            return;
        }

        if !abs.x.is_nan() {
            abs.x = abs.x.clamp(0.0, 1.0);
        }
        if !abs.y.is_nan() {
            abs.y = abs.y.clamp(0.0, 1.0);
        }

        // find x and y size of the entire space
        let monitors = monitor_state().monitors();
        let mut top_left = monitors[0].position.get();
        let mut bottom_right = monitors[0].position.get() + monitors[0].size.get();
        for m in monitors.iter().skip(1) {
            let extent = m.logical_box().extent();
            let pos = m.logical_box().pos();
            if extent.x > bottom_right.x {
                bottom_right.x = extent.x;
            }
            if extent.y > bottom_right.y {
                bottom_right.y = extent.y;
            }
            if pos.x < top_left.x {
                top_left.x = pos.x;
            }
            if pos.y < top_left.y {
                top_left.y = pos.y;
            }
        }
        let mut mapped_area = CBox::from_pos_size(top_left, bottom_right - top_left);
        let mut coordinate_transform = wayland::WlOutputTransform::NORMAL;
        let mut mapped_to_source_output = false;

        let output_mapped_area = |output: &str, mapped_area: CBox| -> CBox {
            if output == "current" {
                let plastmonitor = focus_state().monitor();
                if plastmonitor.valid() {
                    return plastmonitor.logical_box();
                }
            } else {
                let pmonitor = monitor_state()
                    .query()
                    .relative_to(focus_state().monitor())
                    .config_string(output)
                    .run();
                if pmonitor.valid() {
                    return pmonitor.logical_box();
                }
            }
            mapped_area
        };

        match dev.get_type() {
            HidType::Tablet => {
                let tab = dynamic_pointer_cast::<Tablet, _>(&dev);
                let bound_output = tab.bound_output.get();
                let bound_box = tab.bound_box.get();
                if !bound_output.is_empty() {
                    mapped_area = output_mapped_area(&bound_output, mapped_area);
                    mapped_area.translate(&bound_box.pos());
                } else if tab.absolute_pos.get() {
                    mapped_area.x = bound_box.x;
                    mapped_area.y = bound_box.y;
                } else {
                    mapped_area.translate(&bound_box.pos());
                }

                if !bound_box.empty() {
                    mapped_area.w = bound_box.w;
                    mapped_area.h = bound_box.h;
                }
            }
            HidType::Touch => {
                let touch = dynamic_pointer_cast::<dyn ITouch, _>(&dev);
                let bound_output = touch.touch_base().bound_output.get();
                if !bound_output.is_empty() {
                    mapped_area = output_mapped_area(&bound_output, mapped_area);
                }
            }
            HidType::Pointer => {
                let pointer = dynamic_pointer_cast::<dyn IPointer, _>(&dev);
                let bound_output = pointer.pointer_base().bound_output.get();
                if !bound_output.is_empty() {
                    mapped_area = output_mapped_area(&bound_output, mapped_area);
                }
            }
            _ => {}
        }

        let sourceoutput = output.lock();
        if sourceoutput.valid() {
            for monitor in &monitors {
                if monitor.output.get() != sourceoutput {
                    continue;
                }

                mapped_area = monitor.logical_box();
                coordinate_transform = monitor.transform.get();
                mapped_to_source_output = true;
                break;
            }
        }

        self.damage_if_software();

        if abs.x.is_nan() || abs.y.is_nan() {
            let mut pos = self.pointer_pos.get();
            pos.x = if abs.x.is_nan() {
                pos.x
            } else {
                mapped_area.x + mapped_area.w * abs.x
            };
            pos.y = if abs.y.is_nan() {
                pos.y
            } else {
                mapped_area.y + mapped_area.h * abs.y
            };
            self.pointer_pos.set(pos);
        } else {
            let mapped = map_normalized_to_box(&abs, &mapped_area, coordinate_transform);
            self.pointer_pos.set(if mapped_to_source_output {
                mapped_area.closest_point(&mapped)
            } else {
                mapped
            });
        }

        self.on_cursor_moved();
        self.recheck_entered_outputs();

        self.damage_if_software();
    }

    fn on_monitor_layout_change(&self) {
        self.current_monitor_layout
            .borrow_mut()
            .monitor_boxes
            .clear();
        for m in monitor_state().monitors() {
            if m.is_mirror() || !m.enabled.get() || m.output.borrow().is_null() {
                continue;
            }

            self.current_monitor_layout
                .borrow_mut()
                .monitor_boxes
                .push(CBox::from_pos_size(m.position.get(), m.size.get()));
        }

        self.damage_if_software();

        self.pointer_pos
            .set(self.closest_valid(&self.pointer_pos.get()));
        self.update_cursor_backend();
        self.recheck_entered_outputs();

        self.damage_if_software();
    }

    /// The representative image's data.
    pub fn current_cursor_image(&self) -> CursorImageData {
        self.current_cursor_image.borrow().data.clone()
    }

    /// The images besides the representative (one per
    /// further output scale), for tests and diagnostics.
    pub fn cursor_images(&self) -> Vec<CursorImageData> {
        self.cursor_images.snapshot()
    }

    pub fn current_cursor_surface(&self) -> Wp<WlSurface> {
        self.current_cursor_image.borrow().surface.clone()
    }

    /// The current cursor texture.
    pub fn get_current_cursor_texture(&self) -> Sp<dyn ITexture> {
        self.cursor_texture_for(None)
    }

    /// The index of the image for `monitor` in the further images,
    /// `None` for the representative.
    fn cursor_image_for_monitor(&self, monitor: &MonitorSp) -> Option<usize> {
        let scale = monitor.scale.get();
        self.cursor_images.position(|image| image.scale == scale)
    }

    /// The image `cursor_image_for_monitor` refers to, by value.
    fn image_for(&self, index: Option<usize>) -> CursorImageData {
        match index {
            Some(i) => self.cursor_images.at(i),
            None => self.current_cursor_image.borrow().data.clone(),
        }
    }

    /// The cursor texture of the image at `index`.
    fn cursor_texture_for(&self, index: Option<usize>) -> Sp<dyn ITexture> {
        let image = self.image_for(index);
        if image.p_buffer.valid() {
            if image.buffer_tex.is_null() {
                let tex = match G_RENDERER.try_pin() {
                    Some(r) => r.create_texture_buffer(image.p_buffer.clone(), true),
                    None => Sp::null(),
                };
                match index {
                    Some(i) => {
                        if let Some(stored) = self.cursor_images.borrow_mut().get_mut(i) {
                            stored.buffer_tex = tex.clone();
                        }
                    }
                    None => self.current_cursor_image.borrow_mut().buffer_tex = tex.clone(),
                }
                return tex;
            }
            return image.buffer_tex;
        }

        let surface = self.current_cursor_image.borrow().surface.clone();
        match surface.try_pin() {
            Some(surface) => surface.resource().current.borrow().texture.clone(),
            None => Sp::null(),
        }
    }

    pub fn attach_pointer(&self, pointer: Sp<dyn IPointer>) {
        if pointer.is_null() {
            return;
        }

        // the listener's members are written into a local struct that is then shared and stored (the `Sp` has no `DerefMut`); nothing observes the order.
        let mut l = PointerListener {
            pointer: pointer.downgrade(),
            ..PointerListener::default()
        };

        let t = self.self_.clone();
        l.destroy = pointer.hid_base().events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.detach_pointer(Sp::null());
            }
        });
        let events = &pointer.pointer_base().pointer_events;
        l.motion = events.motion.listen(|event| {
            G_INPUT_MANAGER.pin().on_mouse_moved(event.clone());

            idle_activity();

            dpms_on_mouse_move();
        });

        l.motion_absolute = events.motion_absolute.listen(|event| {
            G_INPUT_MANAGER.pin().on_mouse_warp(event.clone());

            idle_activity();

            dpms_on_mouse_move();
        });

        let weak = pointer.downgrade();
        l.button = events.button.listen(move |event| {
            G_INPUT_MANAGER.pin().on_mouse_button(*event, weak.lock());
            idle_activity();
        });

        let weak = pointer.downgrade();
        l.axis = events.axis.listen(move |event| {
            G_INPUT_MANAGER.pin().on_mouse_wheel(*event, weak.lock());
            idle_activity();
        });
        l.frame = events
            .frame
            .listen(|_| G_INPUT_MANAGER.pin().on_pointer_frame());

        l.swipe_begin = events.swipe_begin.listen(|event| {
            G_INPUT_MANAGER.pin().on_swipe_begin(*event);

            idle_activity();

            dpms_on_mouse_move();
        });

        l.swipe_end = events.swipe_end.listen(|event| {
            G_INPUT_MANAGER.pin().on_swipe_end(*event);
            idle_activity();
        });

        l.swipe_update = events.swipe_update.listen(|event| {
            G_INPUT_MANAGER.pin().on_swipe_update(*event);
            idle_activity();
        });

        l.pinch_begin = events.pinch_begin.listen(|event| {
            G_INPUT_MANAGER.pin().on_pinch_begin(*event);

            idle_activity();

            dpms_on_mouse_move();
        });

        l.pinch_end = events.pinch_end.listen(|event| {
            G_INPUT_MANAGER.pin().on_pinch_end(*event);

            idle_activity();
        });

        l.pinch_update = events.pinch_update.listen(|event| {
            G_INPUT_MANAGER.pin().on_pinch_update(*event);

            idle_activity();
        });

        l.hold_begin = events.hold_begin.listen(|event| {
            if let Some(gestures) =
                crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES.try_pin()
            {
                gestures.hold_begin(event.time_ms, event.fingers);
            }
            idle_activity();
        });

        l.hold_end = events.hold_end.listen(|event| {
            if let Some(gestures) =
                crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES.try_pin()
            {
                gestures.hold_end(event.time_ms, event.cancelled);
            }
            idle_activity();
        });

        self.pointer_listeners.push(make_shared(l));

        log!(
            Debug,
            "Attached pointer {} to global",
            pointer.hid_base().config_name.get()
        );
    }

    pub fn attach_touch(&self, touch: Sp<dyn ITouch>) {
        if touch.is_null() {
            return;
        }

        let mut l = TouchListener {
            touch: touch.downgrade(),
            ..TouchListener::default()
        };

        let t = self.self_.clone();
        l.destroy = touch.hid_base().events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.detach_touch(Sp::null());
            }
        });

        let events = &touch.touch_base().touch_events;
        l.down = events.down.listen(|event| {
            G_INPUT_MANAGER.pin().on_touch_down(event.clone());

            idle_activity();

            dpms_on_mouse_move();
        });

        let weak = touch.downgrade();
        l.up = events.up.listen(move |event| {
            G_INPUT_MANAGER.pin().on_touch_up(*event, weak.lock());
            idle_activity();
        });

        let weak = touch.downgrade();
        l.motion = events.motion.listen(move |event| {
            G_INPUT_MANAGER.pin().on_touch_move(*event, weak.lock());
            idle_activity();
        });

        let weak = touch.downgrade();
        l.cancel = events
            .cancel
            .listen(move |event| G_INPUT_MANAGER.pin().on_touch_cancel(*event, weak.lock()));

        l.frame = events
            .frame
            .listen(|_| G_SEAT_MANAGER.pin().send_touch_frame());

        self.touch_listeners.push(make_shared(l));

        log!(
            Debug,
            "Attached touch {} to global",
            touch.hid_base().config_name.get()
        );
    }

    pub fn attach_tablet(&self, tablet: Sp<Tablet>) {
        if tablet.is_null() {
            return;
        }

        let mut l = TabletListener {
            tablet: tablet.downgrade(),
            ..TabletListener::default()
        };

        let t = self.self_.clone();
        l.destroy = tablet.hid_base().events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.detach_tablet(Sp::null());
            }
        });

        let events = &tablet.tablet_events;
        l.axis = events.axis.listen(|event| {
            G_INPUT_MANAGER.pin().on_tablet_axis(event.clone());

            if !event.tablet.enabled.get() {
                return;
            }

            idle_activity();

            dpms_on_mouse_move();
        });

        l.proximity = events.proximity.listen(|event| {
            G_INPUT_MANAGER.pin().on_tablet_proximity(event.clone());

            if !event.tablet.enabled.get() {
                return;
            }

            idle_activity();
        });

        l.tip = events.tip.listen(|event| {
            G_INPUT_MANAGER.pin().on_tablet_tip(event.clone());

            if !event.tablet.enabled.get() {
                return;
            }

            idle_activity();

            dpms_on_mouse_move();
        });

        l.button = events.button.listen(|event| {
            G_INPUT_MANAGER.pin().on_tablet_button(event.clone());

            if !event.tablet.enabled.get() {
                return;
            }

            idle_activity();
        });

        self.tablet_listeners.push(make_shared(l));

        log!(
            Debug,
            "Attached tablet {} to global",
            tablet.hid_base().config_name.get()
        );
    }

    pub fn detach_pointer(&self, pointer: Sp<dyn IPointer>) {
        self.pointer_listeners
            .erase_if(|e| e.pointer.expired() || e.pointer == pointer);
    }

    pub fn detach_touch(&self, touch: Sp<dyn ITouch>) {
        self.touch_listeners
            .erase_if(|e| e.touch.expired() || e.touch == touch);
    }

    pub fn detach_tablet(&self, tablet: Sp<Tablet>) {
        self.tablet_listeners
            .erase_if(|e| e.tablet.expired() || e.tablet == tablet);
    }

    /// Damages the cursor on `monitor` (`skip_frame_schedule` is false by default):
    /// this is needed e.g. during screensharing where the software cursors
    /// aren't locked during the cursor move, but they are rendered later.
    pub fn damage_cursor(&self, monitor: MonitorSp, skip_frame_schedule: bool) {
        for mw in self.monitor_states.snapshot() {
            if mw.monitor != monitor {
                continue;
            }

            let b = self
                .image_for(self.cursor_image_for_monitor(&monitor))
                .logical_box(&self.pointer_pos.get())
                .intersection(&monitor.logical_box());

            if b.empty() {
                return;
            }

            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.damage_box_skip(&b, skip_frame_schedule);
            }

            return;
        }
    }

    pub fn cursor_size_logical(&self) -> Vector2D {
        self.current_cursor_image.borrow().logical_size()
    }

    pub fn add_transformer(&self, transformer: &Sp<PointerTransformer>) {
        if transformer.is_null() {
            return;
        }

        if self.transform_depth.get() > 0 {
            self.pending_transformer_mutations
                .push(TransformerMutation {
                    transformer: transformer.clone(),
                    add: true,
                });
            return;
        }

        if self.transformers.any(|t| t == transformer) {
            return;
        }

        self.transformers.push(transformer.clone());
    }

    pub fn remove_transformer(&self, transformer: &Sp<PointerTransformer>) {
        if transformer.is_null() {
            return;
        }

        if self.transform_depth.get() > 0 {
            self.pending_transformer_mutations
                .push(TransformerMutation {
                    transformer: transformer.clone(),
                    add: false,
                });
            return;
        }

        self.transformers.erase_if(|t| t == transformer);
    }

    /// Whether it has transformers.
    pub fn has_transformers(&self) -> bool {
        !self.transformers.is_empty()
    }

    /// Applies the transformer mutations that were queued.
    fn apply_pending_transformer_mutations(&self) {
        let mutations = self.pending_transformer_mutations.replace(Vec::new());

        for mutation in &mutations {
            if mutation.add {
                self.add_transformer(&mutation.transformer);
            } else {
                self.remove_transformer(&mutation.transformer);
            }
        }
    }
}

fn idle_activity() {
    if let Some(idle) = crate::protocols::idle_notify::PROTO_IDLE.try_pin() {
        idle.on_activity();
    }
}

/// Whether the input is locked.
///
/// Without the input manager (tests that warp the
/// cursor through actions) the input is not locked.
fn input_locked() -> bool {
    G_INPUT_MANAGER.try_pin().is_some_and(|im| im.is_locked())
}

fn dpms_on_mouse_move() {
    let pmousedpms = ConfigValue::<Integer>::new("misc:mouse_move_enables_dpms");
    if !G_COMPOSITOR.pin().dpms_state_on.get() && pmousedpms.get() != 0 {
        let _ = config_actions::dpms(TogglableAction::Enable, None);
    }
}

global!(static POINTER_MANAGER: PointerManager);

thread_local! {
    /// Whether `mgr()` was not called yet on this thread (the manager is
    /// created on the first call).
    static FIRST_USE: Cell<bool> = const { Cell::new(true) };
}

/// The global pointer manager, created on the first call; the compositor's
/// startup replaces it and its teardown resets it, after which it stays
/// unset.
pub fn mgr() -> &'static Global<PointerManager> {
    let first = FIRST_USE.try_with(|f| f.replace(false)).unwrap_or(false);
    if first && !POINTER_MANAGER.valid() {
        POINTER_MANAGER.set(hyperwm_utils::memory::make_unique_cyclic(
            PointerManager::new,
        ));
    }
    &POINTER_MANAGER
}
