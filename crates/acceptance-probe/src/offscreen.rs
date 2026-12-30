// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Offscreen frames for the render probes: a monitor-sized private
// framebuffer that the renderer draws into with its own entry points, read
// back as ARGB8888 pixels.

use std::cell::{Cell, RefCell};

use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, ShmAttrs, buffer_base_destructor,
};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::helpers::cm::color_management::default_srgb_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::protocols::types::buffer::{
    CompositorBufferBase, CompositorBufferReference, ICompositorBuffer,
    compositor_buffer_lock_base, compositor_buffer_locked_base, compositor_buffer_unlock_base,
};
use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
use hyperwm_compositor::render::renderer::{G_RENDERER, Renderer};
use hyperwm_compositor::render::scene_resources::{SceneBufferDescription, SceneResources};
use hyperwm_compositor::render::types::{RenderMode, RenderOptions};
use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared};
use hyperwm_utils::upcast;

/// A shm buffer the framebuffer read-back writes into (ARGB8888).
pub(crate) struct PixelBuffer {
    pub(crate) base: BufferBase,
    compositor_base: CompositorBufferBase,
    size: Vector2D,
    pub(crate) pixels: RefCell<Vec<u8>>,
    locks: Cell<u32>,
}

impl PixelBuffer {
    /// A zero-filled buffer of `size`.
    pub(crate) fn new(size: Vector2D) -> Sp<PixelBuffer> {
        let buffer = make_shared(PixelBuffer {
            base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            size,
            pixels: RefCell::new(vec![0u8; size.x as usize * size.y as usize * 4]),
            locks: Cell::new(0),
        });
        buffer.base.size.set(size);
        buffer
    }
}

impl Object for PixelBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(PixelBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl IBuffer for PixelBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }
    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }
    fn type_(&self) -> BufferType {
        BufferType::Shm
    }
    fn update(&self, _: &Region) {}
    fn is_synchronous(&self) -> bool {
        true
    }
    fn good(&self) -> bool {
        true
    }
    fn shm(&self) -> ShmAttrs {
        ShmAttrs {
            success: true,
            fd: -1,
            format: DRM_FORMAT_ARGB8888,
            size: self.size,
            stride: (self.size.x as i32) * 4,
            offset: 0,
        }
    }
    fn begin_data_ptr(&self, _: u32) -> (*mut u8, u32, usize) {
        let mut pixels = self.pixels.borrow_mut();
        let len = pixels.len();
        (pixels.as_mut_ptr(), DRM_FORMAT_ARGB8888, len)
    }
    fn lock(&self) {
        self.locks.set(self.locks.get() + 1);
        compositor_buffer_lock_base(self);
    }
    fn unlock(&self) {
        self.locks.set(self.locks.get().saturating_sub(1));
        compositor_buffer_unlock_base(self);
    }
    fn send_release(&self) {
        // No client resource stands behind this buffer: nothing to release.
    }
    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for PixelBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// The pixels of an offscreen frame (ARGB8888, `width` pixels per row).
pub(crate) struct Frame {
    pub(crate) pixels: Vec<u8>,
    pub(crate) width: usize,
    pub(crate) height: usize,
}

impl Frame {
    /// The pixel at (x, y) as 0xAARRGGBB, `None` outside the frame.
    pub(crate) fn argb(&self, x: i64, y: i64) -> Option<u32> {
        if x < 0 || y < 0 || x as usize >= self.width || y as usize >= self.height {
            return None;
        }
        let at = (y as usize * self.width + x as usize) * 4;
        let p = &self.pixels[at..at + 4];
        Some(u32::from_ne_bytes([p[0], p[1], p[2], p[3]]))
    }
}

/// Renders one frame of `monitor` into a private framebuffer of the
/// monitor's transformed size, starting from transparent black, calls
/// `draw` for what the frame shows, and returns the pixels read back. Fails
/// with a reason when a frame is being rendered already (a probe must not
/// nest in a frame) or the framebuffer cannot be made.
pub(crate) fn render_offscreen(
    monitor: &MonitorSp,
    label: &str,
    draw: impl FnOnce(&Renderer),
) -> Result<Frame, String> {
    let renderer = G_RENDERER
        .try_pin()
        .ok_or_else(|| "The renderer does not exist".to_string())?;
    if renderer.context.active() {
        return Err("A frame is being rendered".to_string());
    }
    let size = monitor.transformed_size.get();
    let (width, height) = (size.x as usize, size.y as usize);
    let buffer = PixelBuffer::new(size);
    let framebuffer = renderer.create_fb(label);
    if !framebuffer.valid() || !framebuffer.alloc(size.x as i32, size.y as i32, DRM_FORMAT_ARGB8888)
    {
        return Err("Could not allocate the probe framebuffer".to_string());
    }
    framebuffer.set_image_description(default_srgb_image_description());
    let options = RenderOptions {
        scene_resources: make_shared(SceneResources::new_isolated(
            renderer.create_fb(label),
            Some(SceneBufferDescription {
                format: DRM_FORMAT_ARGB8888,
                image_description: default_srgb_image_description(),
            }),
        )),
        ..RenderOptions::default()
    };
    let mut damage = Region::from_box(&CBox::new(0.0, 0.0, size.x, size.y));
    if !renderer.begin_render(
        monitor,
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
    draw(&renderer);
    renderer.end_render(None);
    context.rendering_snapshot.set(false);
    let reference = CompositorBufferReference::new(upcast!(buffer.clone(), dyn ICompositorBuffer));
    if !framebuffer.read_pixels(reference, 0, 0, 0, 0) {
        return Err("The framebuffer read-back failed".to_string());
    }
    let pixels = buffer.pixels.borrow().clone();
    Ok(Frame {
        pixels,
        width,
        height,
    })
}
