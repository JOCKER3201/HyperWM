// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The cursor manager is a thread-local `Global` that the compositor's startup sets (`mgr().set(make_unique_cyclic(CursorManager::new))`) and its teardown resets; it is unset before startup.
// A cursor image is an owned ARGB32 pixel buffer (`CursorBuffer::new_from_pixels`).
// The layout-changed listener is a member of the manager (a function-static listener would outlive the manager and keep its first `this`).
// The animation timer's callback captures the manager as a `Wp`.
// `set_xwayland_cursor` reaches the XWayland server through `try_pin()` (no XWayland, no X cursor).

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BufferBase, BufferType, IBuffer, ShmAttrs, buffer_base_destructor,
};
use hyperwm_utils::global;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Up, Wp, make_shared, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::desktop::view::wl_surface::WlSurface;
use crate::event::event_bus;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::xcursor_manager::{XCursorManager, XCursors};
use crate::pointer::pointer_manager;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The DRM format ARGB8888.
const DRM_FORMAT_ARGB8888: u32 = u32::from_le_bytes(*b"AR24");

/// Reads an integer from an environment variable; 0 for an unset or
/// unparsable value (an unparsable value is logged).
fn env_size(name: &str) -> i32 {
    let mut size = 0;
    if let Ok(value) = std::env::var(name) {
        match hyperwm_utils::string::stoi::stoi(&value) {
            Ok(v) => size = v,
            Err(_) => log!(Warn, "Invalid {} value \"{}\"", name, value),
        }
    }
    size
}

/// A cursor image as a backend buffer.
pub struct CursorBuffer {
    base: BufferBase,
    /// The hotspot of the image.
    hotspot: Vector2D,
    /// The pixel bytes.
    data: Mut<Vec<u8>>,
    /// The bytes per row.
    stride: usize,
}

impl Object for CursorBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(CursorBuffer: dyn IBuffer);

impl CursorBuffer {
    /// Makes a buffer from native-endian ARGB32 pixel bytes: copies
    /// `size.y * 4 * size.x` bytes.
    pub fn new_from_pixels(pixel_data: &[u8], size: &Vector2D, hotspot: &Vector2D) -> CursorBuffer {
        let stride = (4.0 * size.x) as usize;
        let s = CursorBuffer {
            base: BufferBase::default(),
            hotspot: *hotspot,
            data: Mut::new(Vec::new()),
            stride,
        };
        s.base.size.set(*size);

        let len = (size.y as i32).max(0) as usize * stride;
        s.data.set(pixel_data[..len.min(pixel_data.len())].to_vec());
        s
    }

    /// The hotspot the buffer was made with.
    pub fn hotspot(&self) -> Vector2D {
        self.hotspot
    }
}

impl IBuffer for CursorBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    /// The buffer capabilities: data pointer access.
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_DATAPTR
    }

    /// The buffer type: shared memory.
    fn type_(&self) -> BufferType {
        BufferType::Shm
    }

    /// Updates the buffer (nothing to do: the contents are static).
    fn update(&self, damage: &Region) {
        let _ = damage;
    }

    /// Whether the updates to this buffer are synchronous, that is, happen
    /// on the CPU.
    fn is_synchronous(&self) -> bool {
        true
    }

    /// Whether the buffer is usable (always).
    fn good(&self) -> bool {
        true
    }

    /// The shared-memory attributes of the buffer.
    fn shm(&self) -> ShmAttrs {
        ShmAttrs {
            success: true,
            format: DRM_FORMAT_ARGB8888,
            size: self.base.size.get(),
            stride: self.stride as i32,
            ..ShmAttrs::default()
        }
    }

    /// Gives CPU access to the pixel data: pointer, format and stride.
    fn begin_data_ptr(&self, flags: u32) -> (*mut u8, u32, usize) {
        let _ = flags;
        (
            self.data.borrow_mut().as_mut_ptr(),
            DRM_FORMAT_ARGB8888,
            self.stride,
        )
    }

    /// Ends the CPU access started by `begin_data_ptr`.
    fn end_data_ptr(&self) {}
}

/// Manages the actual image (texture) and size of the cursor.
pub struct CursorManager {
    our_buffer_connected: Cell<bool>,
    cursor_buffers: Mut<Vec<Sp<CursorBuffer>>>,

    xcursor: Up<XCursorManager>,
    current_xcursor: Mut<Sp<XCursors>>,

    last_cursor_name: Mut<String>,
    theme: Mut<String>,
    size: Cell<i32>,
    cursor_scale: Cell<f32>,

    scales: Mut<Vec<f32>>,

    animation_timer: Mut<Sp<EventLoopTimer>>,
    current_animation_frame: Cell<i32>,

    /// The listener of monitor layout changes.
    layout_changed: Mut<ListenerHandle>,
}

impl Object for CursorManager {
    fn destructor(&self) {
        let timer = self.animation_timer.get();
        if timer.valid() {
            if let Some(event_loop) = G_EVENT_LOOP_MANAGER.try_pin() {
                event_loop.remove_timer(timer);
                self.animation_timer.reset();
            }
        }
    }
}

hyperwm_utils::impl_castable!(CursorManager);

impl CursorManager {
    /// Creates the manager: loads the Xcursor theme and starts the animation
    /// timer.
    pub fn new(this: &Wp<CursorManager>) -> CursorManager {
        let theme = String::new();
        let s = CursorManager {
            our_buffer_connected: Cell::new(false),
            cursor_buffers: Mut::new(Vec::new()),
            xcursor: make_unique(XCursorManager::new()),
            current_xcursor: Mut::new(Sp::null()),
            last_cursor_name: Mut::new("left_ptr".to_string()),
            theme: Mut::new(theme),
            size: Cell::new(0),
            cursor_scale: Cell::new(1.0),
            scales: Mut::new(Vec::new()),
            animation_timer: Mut::new(Sp::null()),
            current_animation_frame: Cell::new(0),
            layout_changed: Mut::new(ListenerHandle::default()),
        };

        // the cursor size: XCURSOR_SIZE, defaulting to 24
        s.size.set(env_size("XCURSOR_SIZE"));

        if s.size.get() <= 0 {
            log!(Warn, "XCURSOR_SIZE size not set, defaulting to size 24");
            s.size.set(24);
        }

        let xcursor_theme =
            std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".to_string());
        s.xcursor
            .load_theme(&xcursor_theme, s.size.get(), s.cursor_scale.get());

        let t = this.clone();
        s.animation_timer.set(make_shared(EventLoopTimer::new(
            None,
            Rc::new(move |_self_timer| {
                if let Some(cursor_mgr) = t.try_pin() {
                    cursor_mgr.tick_animated_cursor();
                }
            }),
        )));
        G_EVENT_LOOP_MANAGER
            .pin()
            .add_timer(s.animation_timer.get());

        s.update_theme();

        let t = this.clone();
        s.layout_changed.set(
            event_bus::bus()
                .events
                .monitor
                .layout_changed
                .listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.update_theme();
                    }
                }),
        );

        s
    }

    /// The buffer of the cursor image the manager set last (null if none).
    pub fn get_cursor_buffer(&self) -> Sp<dyn IBuffer> {
        match self.cursor_buffers.borrow().last() {
            Some(buf) => upcast!(buf.clone(), dyn IBuffer),
            None => Sp::null(),
        }
    }

    /// Sets the cursor image from a client surface; a null surface hides the
    /// cursor.
    pub fn set_cursor_surface(&self, surf: Sp<WlSurface>, hotspot: Vector2D) {
        self.animation_timer.pin().update_timeout(None);
        if surf.is_null() || surf.resource().is_null() {
            pointer_manager::mgr().pin().reset_cursor_image(true);
        } else {
            pointer_manager::mgr()
                .pin()
                .set_cursor_surface(surf, hotspot);
        }

        self.our_buffer_connected.set(false);
    }

    /// Sets the cursor image from a buffer.
    pub fn set_cursor_buffer(&self, buf: Sp<CursorBuffer>, hotspot: &Vector2D, scale: f32) {
        self.cursor_buffers.push(buf);
        pointer_manager::mgr()
            .pin()
            .set_cursor_buffer(self.get_cursor_buffer(), hotspot, scale);
        if self.cursor_buffers.len() > 1 {
            let front = self.cursor_buffers.at(0);
            self.cursor_buffers.erase_if(|b| *b == front);
        }

        self.our_buffer_connected.set(true);
    }

    /// Arms the animation timer for `delay` milliseconds (disarms it for a
    /// delay of 0 or less) and records the current frame.
    pub fn set_animation_timer(&self, frame: i32, delay: i32) {
        if delay > 0 {
            // arm
            self.animation_timer
                .pin()
                .update_timeout(Some(Duration::from_millis(delay as u64)));
        } else {
            // disarm
            self.animation_timer.pin().update_timeout(None);
        }

        self.current_animation_frame.set(frame);
    }

    /// Sets the cursor image from a theme cursor name.
    pub fn set_cursor_from_name(&self, name: &str) {
        self.last_cursor_name.set(name.to_string());

        let scale = self.cursor_scale.get().ceil();

        let xcursor = self
            .xcursor
            .get_shape(name, self.size.get(), self.cursor_scale.get());
        let icon = xcursor.images[0].clone();
        let buf = make_shared(CursorBuffer::new_from_pixels(
            &pixels_as_bytes(&icon.pixels),
            &icon.size,
            &icon.hotspot,
        ));
        self.set_cursor_buffer(buf, &(icon.hotspot / f64::from(scale)), scale);

        self.current_xcursor.set(xcursor.clone());

        let mut delay = 0;
        let frame = 0;
        if xcursor.images.len() > 1 {
            delay = xcursor.images[frame as usize].delay as i32;
        }

        self.set_animation_timer(frame, delay);
    }

    /// Advances an animated cursor to its next frame.
    pub fn tick_animated_cursor(&self) {
        if !self.our_buffer_connected.get()
            || pointer_manager::mgr().pin().current_cursor_image().p_buffer
                != self.get_cursor_buffer()
        {
            self.animation_timer.pin().update_timeout(None);
            return;
        }

        let current = self.current_xcursor.get();
        if current.valid() && current.images.len() > 1 {
            self.current_animation_frame
                .set(self.current_animation_frame.get() + 1);

            if self.current_animation_frame.get() as usize >= current.images.len() {
                self.current_animation_frame.set(0);
            }

            let scale = self.cursor_scale.get().ceil();
            let icon = current.images[self.current_animation_frame.get() as usize].clone();
            let buf = make_shared(CursorBuffer::new_from_pixels(
                &pixels_as_bytes(&icon.pixels),
                &icon.size,
                &icon.hotspot,
            ));
            self.set_cursor_buffer(buf, &(icon.hotspot / f64::from(scale)), scale);
            let delay = current.images[self.current_animation_frame.get() as usize].delay as i32;
            self.set_animation_timer(self.current_animation_frame.get(), delay);
        }
    }

    /// Sets the cursor of the X11 root window from the theme's `left_ptr`.
    pub fn set_xwayland_cursor(&self) {
        let xwayland = crate::xwayland::xwayland::G_XWAYLAND.try_pin();
        let xcursor = self.xcursor.get_shape("left_ptr", self.size.get(), 1.0);
        let icon = xcursor.images[0].clone();

        if let Some(xwayland) = xwayland {
            xwayland.set_cursor(
                &pixels_as_bytes(&icon.pixels),
                (icon.size.x * 4.0) as u32,
                icon.size,
                icon.hotspot,
            );
        }
    }

    /// Recomputes the cursor scale from the monitors and sets the cursor image
    /// again if the manager's image is the current one.
    pub fn update_theme(&self) {
        let mut highest_scale: f32 = 1.0;
        let restore_cursor = self.our_buffer_connected.get()
            && pointer_manager::mgr().pin().current_cursor_image().p_buffer
                == self.get_cursor_buffer();

        self.scales.clear();

        for m in monitor_state().monitors() {
            let scale = m.scale.get();
            if scale > highest_scale {
                highest_scale = scale;
            }
            if !self.scales.any(|s| *s == scale) {
                self.scales.push(scale);
            }
        }

        if self.scales.is_empty() {
            self.scales.push(1.0);
        }

        self.cursor_scale.set(highest_scale);

        for m in monitor_state().monitors() {
            m.force_full_frames.set(5);
            m.schedule_frame_reason(
                hyperwm_backend::output::output::ScheduleFrameReason::CursorShape,
            );
        }
        if restore_cursor {
            self.set_cursor_from_name(&self.last_cursor_name.get());
        }
    }

    /// Changes the cursor theme and size, and loads the Xcursor theme (the
    /// `XCURSOR_THEME` theme or `default` for an empty name).
    pub fn change_theme(&self, name: &str, size: i32) -> bool {
        self.theme.set(name.to_string());
        self.size.set(if size <= 0 { 24 } else { size });
        let xcursor_theme =
            std::env::var("XCURSOR_THEME").unwrap_or_else(|_| "default".to_string());

        let theme = self.theme.get();
        self.xcursor.load_theme(
            if theme.is_empty() {
                &xcursor_theme
            } else {
                &theme
            },
            self.size.get(),
            self.cursor_scale.get(),
        );

        self.update_theme();

        true
    }

    /// Reads the cursor theme and size from the desktop settings.
    pub fn sync_gsettings(&self) {
        self.xcursor.sync_gsettings();
    }

    /// The cursor size multiplied by the cursor scale.
    pub fn get_scaled_size(&self) -> f32 {
        self.size.get() as f32 * self.cursor_scale.get()
    }

    /// The theme name, for tests and diagnostics.
    pub fn theme(&self) -> String {
        self.theme.get()
    }

    /// The nominal cursor size, for tests and diagnostics.
    pub fn size(&self) -> i32 {
        self.size.get()
    }

    /// The Xcursor manager, for tests and diagnostics.
    pub fn xcursor(&self) -> &XCursorManager {
        &self.xcursor
    }
}

/// The native-endian bytes of the pixels.
fn pixels_as_bytes(pixels: &[u32]) -> Vec<u8> {
    pixels.iter().flat_map(|p| p.to_ne_bytes()).collect()
}

global!(static CURSOR_MANAGER: CursorManager);

/// The cursor manager: set by the compositor's startup; unset before
/// it.
pub fn mgr() -> &'static Global<CursorManager> {
    &CURSOR_MANAGER
}
