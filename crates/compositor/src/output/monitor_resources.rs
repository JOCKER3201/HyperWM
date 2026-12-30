// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Members written after construction are `Mut` (the resources are held as `Up` by the shared `Monitor`).
// Members written after construction are `Mut` (the resources are held as `Up` by the shared `Monitor`).
// The renderer's factories (`create_stencil_texture`, `create_fb`, `create_texture`) are reached through `try_pin` and give null while no renderer is installed (tests of other units); the framebuffer and texture calls on those results are skipped while they are null.
// The work buffer pools' factory closures capture the stencil texture and the monitor weakly instead of the resources themselves; the stencil texture is never reassigned after construction.
// The overloads of `get_unused_work_buffer` are `get_unused_work_buffer`, `get_unused_work_buffer_size` and `get_unused_work_buffer_format`; those of `mark_mirror_fb_stale` are `mark_mirror_fb_stale_damage` and `mark_mirror_fb_stale`.
// Callbacks that are passed and not stored are `&dyn Fn(Sp<dyn IFramebuffer>)`.
// `prepare_work_buffer_release` has nothing to do on Vulkan (there is no current context to make current), so it is a no-op.
// The screenshare manager is reached through `try_pin`: without one (tests of other units, before startup) the output counts as not being shared in `should_keep_mirror_fb`.

use std::rc::Rc;

use hyperwm_drm::{DRM_FORMAT_XRGB8888, DRM_FORMAT_XRGB2101010};
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::config::config_value::ConfigValue;
use crate::helpers::cm::color_management::{
    PImageDescription, TransferFunction, default_srgb_image_description,
};
use crate::helpers::format::DrmFormatCode;
use crate::output::monitor::Monitor;
use crate::output::work_buffer_pool::WorkBufferPool;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;
use crate::render::scene_resources::SceneResources;
use crate::render::texture::ITexture;

/// Prepares the work buffer release.
fn prepare_work_buffer_release() {
    // Timer expiry also runs when no frame has made the rendering context current.
    // There is no rendering context to make current on Vulkan (see the file header).
}

/// Creates a framebuffer through the renderer, null without the renderer.
fn create_fb(name: &str) -> Sp<dyn IFramebuffer> {
    match G_RENDERER.try_pin() {
        Some(renderer) => renderer.create_fb(name),
        None => Sp::null(),
    }
}

/// The render resources of a monitor: framebuffers, textures and work buffers.
pub struct MonitorResources {
    pub mirror_tex: Mut<Sp<dyn ITexture>>,

    /// The stencil texture. TODO fix blur ignore alpha and remove
    pub stencil_tex: Sp<dyn ITexture>,
    pub blur_fb: Sp<dyn IFramebuffer>,

    monitor_mirror_fb: Mut<Sp<dyn IFramebuffer>>,
    mirror_fb_stale_damage: Mut<Region>,
    monitor: Wp<Monitor>,
    /// The DRM format (read by the monitor).
    pub(crate) drm_format: DrmFormatCode,
    /// The size (read by the monitor).
    pub(crate) size: Vector2D,
    /// The image description (read by the monitor).
    pub(crate) image_description: Mut<PImageDescription>,
    mirror_fb_valid: Mut<bool>,
    mirror_fb_needs_full_refresh: Mut<bool>,

    work_buffers: WorkBufferPool,
    sized_work_buffers: WorkBufferPool,
    scene_resources: Mut<Sp<SceneResources>>,
}

impl Object for MonitorResources {}
hyperwm_utils::impl_castable!(MonitorResources);

impl MonitorResources {
    /// Creates the resources of a monitor for a format, a size and an image
    /// description.
    pub fn new(
        monitor: Wp<Monitor>,
        format: DrmFormatCode,
        size: Vector2D,
        image_description: PImageDescription,
    ) -> MonitorResources {
        let stencil_tex: Sp<dyn ITexture> = match G_RENDERER.try_pin() {
            Some(renderer) => renderer.create_stencil_texture(size.x as i32, size.y as i32),
            None => Sp::null(),
        };
        let blur_fb = create_fb(&format!("Monitor {} blur FB", monitor.pin().name.get()));

        let work_buffers = {
            let stencil = stencil_tex.clone();
            let monitor = monitor.clone();
            WorkBufferPool::new(
                Rc::new(move || {
                    let buffer =
                        create_fb(&format!("Monitor {} workbuffer", monitor.pin().name.get()));
                    if buffer.valid() {
                        buffer.add_stencil(stencil.clone());
                    }
                    buffer
                }),
                Rc::new(prepare_work_buffer_release),
                u64::MAX,
            )
        };
        let sized_work_buffers = {
            let monitor = monitor.clone();
            WorkBufferPool::new(
                Rc::new(move || {
                    create_fb(&format!(
                        "Monitor {} sized workbuffer",
                        monitor.pin().name.get()
                    ))
                }),
                Rc::new(prepare_work_buffer_release),
                WorkBufferPool::BYTE_LIMIT,
            )
        };

        let s = MonitorResources {
            mirror_tex: Mut::new(Sp::null()),
            stencil_tex,
            blur_fb,
            monitor_mirror_fb: Mut::new(Sp::null()),
            mirror_fb_stale_damage: Mut::new(Region::default()),
            monitor: monitor.clone(),
            drm_format: format,
            size,
            image_description: Mut::new(image_description),
            mirror_fb_valid: Mut::new(false),
            mirror_fb_needs_full_refresh: Mut::new(true),
            work_buffers,
            sized_work_buffers,
            scene_resources: Mut::new(Sp::null()),
        };

        s.init_fb(s.blur_fb.clone());
        monitor.pin().blur_fb_dirty.set(true);
        s.scene_resources
            .set(make_shared(SceneResources::new_monitor(monitor.clone())));
        s
    }

    pub fn scene_resources(&self) -> Sp<SceneResources> {
        self.scene_resources.get()
    }

    /// Prepares the scene resources.
    pub fn prepare_scene_resources(&self, resources: &SceneResources) -> bool {
        resources.prepare(&self.size, self.drm_format, self.image_description.get())
    }

    /// Inits the fb.
    fn init_fb(&self, fb: Sp<dyn IFramebuffer>) {
        // A null framebuffer (no renderer) is skipped.
        if !fb.valid() {
            return;
        }
        fb.add_stencil(self.stencil_tex.clone());
        fb.alloc(self.size.x as i32, self.size.y as i32, self.drm_format);
        fb.set_image_description(self.image_description.get());
    }

    /// Sets the image description (crate-private; the monitor calls it).
    pub(crate) fn set_image_description(&self, image_description: PImageDescription) {
        if self.image_description.get() == image_description {
            return;
        }
        self.image_description.set(image_description.clone());
        if self.blur_fb.valid() {
            self.blur_fb
                .set_image_description(image_description.clone());
        }
        self.work_buffers
            .set_image_description(image_description.clone());
        self.sized_work_buffers
            .set_image_description(image_description);
        let mirror_fb = self.monitor_mirror_fb.get();
        if mirror_fb.valid() {
            mirror_fb.set_image_description(self.get_mirror_tex_image_description());
        }
        let mirror_tex = self.mirror_tex.get();
        if mirror_tex.valid() {
            mirror_tex
                .texture_base()
                .image_description
                .set(self.get_mirror_tex_image_description());
        }
        self.invalidate_mirror_fb();
    }

    /// Returns the unused work buffer.
    pub fn get_unused_work_buffer(&self) -> Sp<dyn IFramebuffer> {
        self.work_buffers.acquire(
            &self.size,
            self.drm_format,
            self.image_description.get(),
            false,
        )
    }

    /// Returns the unused work buffer size.
    pub fn get_unused_work_buffer_size(&self, size: &Vector2D) -> Sp<dyn IFramebuffer> {
        self.sized_work_buffers
            .acquire(size, self.drm_format, self.image_description.get(), false)
    }

    /// An unused work buffer of a format and an image description (and
    /// optionally a size).
    pub fn get_unused_work_buffer_format(
        &self,
        format: DrmFormatCode,
        image_description: PImageDescription,
        size: Option<Vector2D>,
    ) -> Sp<dyn IFramebuffer> {
        if !image_description.valid() {
            return Sp::null();
        }

        match size {
            Some(size) => self
                .sized_work_buffers
                .acquire(&size, format, image_description, true),
            None => self
                .work_buffers
                .acquire(&self.size, format, image_description, true),
        }
    }

    /// Calls the callback for each unused fb.
    pub fn for_each_unused_fb(&self, callback: &dyn Fn(Sp<dyn IFramebuffer>), include_named: bool) {
        self.work_buffers.for_each_unused(callback);
        self.sized_work_buffers.for_each_unused(callback);
        if include_named {
            if self.blur_fb.valid() && self.blur_fb.is_allocated() && self.blur_fb.strong_ref() < 2
            {
                callback(self.blur_fb.clone());
            }
            if self.has_mirror_fb() && self.monitor_mirror_fb.with(|fb| fb.strong_ref()) < 2 {
                callback(self.monitor_mirror_fb.get());
            }
        }
    }

    /// Returns whether it has mirror fb.
    pub fn has_mirror_fb(&self) -> bool {
        let fb = self.monitor_mirror_fb.get();
        fb.valid() && fb.is_allocated()
    }

    /// Returns whether it should keep mirror fb.
    pub fn should_keep_mirror_fb(&self) -> bool {
        !self.monitor.pin().mirrors.is_empty()
            || crate::managers::screenshare::screenshare_manager::mgr()
                .try_pin()
                .is_some_and(|m| m.is_output_being_ssd(&self.monitor.lock()))
    }

    /// Releases the mirror fb.
    pub fn release_mirror_fb(&self) {
        let fb = self.monitor_mirror_fb.get();
        if fb.valid() {
            fb.release();
        }

        self.invalidate_mirror_fb();
    }

    /// Invalidates the mirror fb.
    pub fn invalidate_mirror_fb(&self) {
        self.mirror_fb_valid.set(false);
        self.mirror_fb_needs_full_refresh.set(true);
        self.mirror_fb_stale_damage.borrow_mut().clear();
    }

    /// Marks the mirror fb stale damage.
    pub fn mark_mirror_fb_stale_damage(&self, damage: &Region) {
        if damage.empty() || !self.has_mirror_fb() || !self.mirror_fb_valid.get() {
            return;
        }

        let bound = Region::from_box(&CBox::from_pos_size(
            Vector2D::default(),
            self.mirror_fb_damage_size(),
        ));
        self.mirror_fb_stale_damage
            .borrow_mut()
            .add(damage)
            .intersect(&bound);
    }

    /// Marks the mirror fb stale.
    pub fn mark_mirror_fb_stale(&self) {
        if !self.has_mirror_fb() || !self.mirror_fb_valid.get() {
            return;
        }

        self.mirror_fb_needs_full_refresh.set(true);
        self.mirror_fb_stale_damage.borrow_mut().clear();
    }

    /// Marks the mirror fb updated.
    pub fn mark_mirror_fb_updated(&self) {
        self.mirror_fb_valid.set(true);
        self.mirror_fb_needs_full_refresh.set(false);
        self.mirror_fb_stale_damage.borrow_mut().clear();
    }

    pub fn pending_mirror_fb_damage(&self) -> Region {
        let damage_size = self.mirror_fb_damage_size();
        if !self.has_mirror_fb()
            || !self.mirror_fb_valid.get()
            || self.mirror_fb_needs_full_refresh.get()
        {
            return Region::from_rect(0.0, 0.0, damage_size.x, damage_size.y);
        }

        self.mirror_fb_stale_damage.borrow().copy()
    }

    pub fn mirror_fb(&self) -> Sp<dyn IFramebuffer> {
        if !self.monitor_mirror_fb.valid() {
            self.monitor_mirror_fb.set(create_fb(&format!(
                "Monitor {} mirror FB",
                self.monitor.pin().name.get()
            )));
        }

        let fb = self.monitor_mirror_fb.get();
        // A null framebuffer (no renderer) is returned as is.
        if fb.valid() && !fb.is_allocated() {
            let format = if self.monitor.pin().active_monitor_rule.borrow().enable_10bit {
                DRM_FORMAT_XRGB2101010
            } else {
                DRM_FORMAT_XRGB8888
            };
            fb.alloc(self.size.x as i32, self.size.y as i32, format);
            fb.set_image_description(self.get_mirror_tex_image_description());
        }

        fb
    }

    /// Returns the mirror texture.
    pub fn get_mirror_texture(&self) -> Sp<dyn ITexture> {
        if self.has_mirror_fb() {
            self.mirror_fb().get_texture()
        } else {
            Sp::null()
        }
    }

    /// Returns the mirror tex image description.
    fn get_mirror_tex_image_description(&self) -> PImageDescription {
        let description = self.image_description.get();
        let tf = description.pin().value().transfer_function;
        if tf == TransferFunction::Gamma22 || tf == TransferFunction::Srgb {
            return description;
        }

        default_srgb_image_description()
    }

    fn mirror_fb_damage_size(&self) -> Vector2D {
        self.monitor.pin().transformed_size.get()
    }

    /// Enables the mirror.
    pub fn enable_mirror(&self) {
        if self.mirror_tex.valid() {
            return;
        }
        let texture: Sp<dyn ITexture> = match G_RENDERER.try_pin() {
            Some(renderer) => renderer.create_texture(),
            None => Sp::null(),
        };
        self.mirror_tex.set(texture.clone());
        // No texture (no renderer): nothing to allocate.
        if !texture.valid() {
            return;
        }
        let format = if self.monitor.pin().active_monitor_rule.borrow().enable_10bit {
            DRM_FORMAT_XRGB2101010
        } else {
            DRM_FORMAT_XRGB8888
        };
        texture.allocate(&Vector2D::new(self.size.x, self.size.y), format);
        texture
            .texture_base()
            .image_description
            .set(self.get_mirror_tex_image_description());
        self.monitor.pin().blur_fb_dirty.set(true);
    }

    /// Disables the mirror.
    pub fn disable_mirror(&self) {
        if self.mirror_tex.valid() {
            self.monitor.pin().blur_fb_dirty.set(true);
        }
        self.mirror_tex.reset();
    }

    /// Refreshes the blur fb.
    pub fn refresh_blur_fb(&self) {
        let pblurenabled =
            ConfigValue::<hyperwm_config::shared::types::Integer>::new("decoration:blur:enabled");

        // A null blur framebuffer (no renderer) is skipped.
        if !self.blur_fb.valid() {
            return;
        }

        // TODO: this is super naive. It does free VRAM, but I don't want to make an auto-initializing wrapper
        // for now and this is good enough.
        if pblurenabled.get() == 0 {
            self.blur_fb.add_stencil(Sp::null());
            self.blur_fb.alloc(1, 1, self.drm_format);
        } else {
            self.blur_fb.add_stencil(self.stencil_tex.clone());
            self.blur_fb
                .alloc(self.size.x as i32, self.size.y as i32, self.drm_format);
        }
    }
}
