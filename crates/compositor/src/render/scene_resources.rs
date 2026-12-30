// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
//
// Dropping the scene resources needs no context handling: on Vulkan there is no context to make current before the blur framebuffer is released, so there is no destructor body.
// The format check (is the format known) is `helpers::format::get_pixel_format_from_drm`.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp};

use crate::desktop::desktop_types::MonitorWp;
use crate::helpers::cm::color_management::PImageDescription;
use crate::helpers::format::{DrmFormatCode, get_pixel_format_from_drm};
use crate::render::framebuffer::IFramebuffer;
use crate::render::texture::ITexture;

/// The scene buffer description.
#[derive(Clone)]
pub struct SceneBufferDescription {
    pub format: DrmFormatCode,
    pub image_description: PImageDescription,
}

impl Default for SceneBufferDescription {
    fn default() -> Self {
        SceneBufferDescription {
            format: hyperwm_drm::DRM_FORMAT_INVALID,
            image_description: PImageDescription::default(),
        }
    }
}

/// The blur framebuffer and flags of a scene (the monitor's adapter, or an isolated capture's own).
/// The monitor adapter uses its existing authoritative flags. Isolated owners retain allocations
/// between sessions, but never reuse previous scene pixels.
pub struct SceneResources {
    monitor: MonitorWp,
    blur_framebuffer: Sp<dyn IFramebuffer>,
    buffer_description: Option<SceneBufferDescription>,
    isolated: bool,
    dirty: Mut<bool>,
    queued: Mut<bool>,
    valid: Mut<bool>,
    prepared: Mut<bool>,
}

impl Object for SceneResources {}

impl SceneResources {
    /// The monitor's adapter.
    pub fn new_monitor(monitor: MonitorWp) -> SceneResources {
        SceneResources {
            monitor,
            blur_framebuffer: Sp::null(),
            buffer_description: None,
            isolated: false,
            dirty: Mut::new(true),
            queued: Mut::new(false),
            valid: Mut::new(false),
            prepared: Mut::new(false),
        }
    }

    /// Isolated resources.
    pub fn new_isolated(
        blur_framebuffer: Sp<dyn IFramebuffer>,
        buffer_description: Option<SceneBufferDescription>,
    ) -> SceneResources {
        SceneResources {
            monitor: MonitorWp::null(),
            blur_framebuffer,
            buffer_description,
            isolated: true,
            dirty: Mut::new(true),
            queued: Mut::new(false),
            valid: Mut::new(false),
            prepared: Mut::new(false),
        }
    }

    pub fn isolated(&self) -> bool {
        self.isolated
    }

    pub fn buffer_description(&self) -> &Option<SceneBufferDescription> {
        &self.buffer_description
    }

    pub fn prepare(
        &self,
        size: &Vector2D,
        format: DrmFormatCode,
        description: PImageDescription,
    ) -> bool {
        if !self.isolated {
            return false;
        }

        self.dirty.set(true);
        self.queued.set(false);
        self.valid.set(false);
        self.prepared.set(false);
        let mut format = format;
        let mut description = description;
        if let Some(buffer_description) = &self.buffer_description {
            format = buffer_description.format;
            description = buffer_description.image_description.clone();
            if !description.valid() {
                return false;
            }
        }

        let valid_dimension = |value: f64| {
            value.is_finite() && value > 0.0 && value <= i32::MAX as f64 && value.floor() == value
        };
        if !self.blur_framebuffer.valid()
            || !valid_dimension(size.x)
            || !valid_dimension(size.y)
            || get_pixel_format_from_drm(format).is_none()
        {
            return false;
        }

        self.blur_framebuffer.disable_mirror();
        if !self
            .blur_framebuffer
            .alloc(size.x as i32, size.y as i32, format)
        {
            return false;
        }

        self.blur_framebuffer.set_image_description(description);
        self.prepared.set(true);
        true
    }

    pub fn blur_framebuffer(&self) -> Sp<dyn IFramebuffer> {
        if self.isolated {
            return self.blur_framebuffer.clone();
        }
        match self.monitor.try_pin() {
            Some(monitor) => monitor.resources().pin().blur_fb.clone(),
            None => Sp::null(),
        }
    }

    pub fn blur_texture(&self) -> Sp<dyn ITexture> {
        if self.isolated && !self.valid.get() {
            return Sp::null();
        }
        let fb = self.blur_framebuffer();
        if fb.valid() {
            fb.get_texture()
        } else {
            Sp::null()
        }
    }

    pub fn can_precompute_blur(&self) -> bool {
        let fb = self.blur_framebuffer();
        (!self.isolated || self.prepared.get()) && fb.valid() && fb.is_allocated()
    }

    pub fn prepare_work_buffer(&self, framebuffer: Sp<dyn IFramebuffer>) -> Sp<dyn IFramebuffer> {
        if !framebuffer.valid() {
            return Sp::null();
        }
        if self.isolated {
            framebuffer.disable_mirror();
        }
        if framebuffer.is_allocated() {
            framebuffer
        } else {
            Sp::null()
        }
    }

    pub fn blur_dirty(&self) -> bool {
        if self.isolated {
            return self.dirty.get();
        }
        match self.monitor.try_pin() {
            Some(monitor) => monitor.blur_fb_dirty.get(),
            None => false,
        }
    }

    /// Sets the blur dirty.
    pub fn set_blur_dirty(&self, dirty: bool) {
        if self.isolated {
            self.dirty.set(dirty);
            if dirty {
                self.valid.set(false);
            }
        } else if let Some(monitor) = self.monitor.try_pin() {
            monitor.blur_fb_dirty.set(dirty);
        }
    }

    pub fn blur_queued(&self) -> bool {
        if self.isolated {
            return self.queued.get();
        }
        match self.monitor.try_pin() {
            Some(monitor) => monitor.blur_fb_should_render.get(),
            None => false,
        }
    }

    /// Sets the blur queued.
    pub fn set_blur_queued(&self, queued: bool) {
        if self.isolated {
            self.queued.set(queued);
        } else if let Some(monitor) = self.monitor.try_pin() {
            monitor.blur_fb_should_render.set(queued);
        }
    }

    pub fn complete_pre_blur(&self) {
        if self.isolated {
            if !self.prepared.get()
                || !self.blur_framebuffer.valid()
                || !self.blur_framebuffer.is_allocated()
            {
                return;
            }
            self.valid.set(true);
        }
        self.set_blur_dirty(false);
        self.set_blur_queued(false);
    }
}
