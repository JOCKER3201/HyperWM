// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md (the
// base). The unit desktop-state of fleet Desktop wrote the interface (the
// fadeouts hold their snapshots as `Sp<dyn IFramebuffer>`) and the unit
// outputs completed the image description for WorkBufferPool and the monitor
// resources; render-vulkan implements it (`render::vk::vk_framebuffer`).
//
// The data members of `IFramebuffer` live in `FramebufferBase`, embedded by each implementation (docs/CONVENTIONS.md, section 6); `internal_alloc` is a required trait method.
// A framebuffer with a name is made with `FramebufferBase::with_name`.

use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_drm::DRM_FORMAT_INVALID;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Sp};

use crate::helpers::cm::color_management::PImageDescription;
use crate::helpers::format::DrmFormatCode;
use crate::log;
use crate::protocols::types::buffer::CompositorBufferReference;
use crate::rassert;
use crate::render::texture::ITexture;

/// The data members of `IFramebuffer`.
pub struct FramebufferBase {
    /// The size.
    pub size: Mut<Vector2D>,
    /// The drm format.
    pub drm_format: Mut<DrmFormatCode>,

    /// The tex.
    pub tex: Mut<Sp<dyn ITexture>>,
    /// The mirror tex.
    pub mirror_tex: Mut<Sp<dyn ITexture>>,
    /// The fb allocated.
    pub fb_allocated: Mut<bool>,

    /// The stencil tex.
    pub stencil_tex: Mut<Sp<dyn ITexture>>,
    /// Name for logging.
    pub name: Mut<String>,

    /// The image description.
    pub image_description: Mut<PImageDescription>,
}

impl Default for FramebufferBase {
    fn default() -> Self {
        FramebufferBase {
            size: Mut::new(Vector2D::default()),
            drm_format: Mut::new(DRM_FORMAT_INVALID),
            tex: Mut::new(Sp::default()),
            mirror_tex: Mut::new(Sp::default()),
            fb_allocated: Mut::new(false),
            stencil_tex: Mut::new(Sp::default()),
            name: Mut::new(String::new()),
            image_description: Mut::new(PImageDescription::default()),
        }
    }
}

impl FramebufferBase {
    pub fn with_name(name: &str) -> FramebufferBase {
        FramebufferBase {
            name: Mut::new(name.to_string()),
            ..FramebufferBase::default()
        }
    }
}

/// The shared default body of `IFramebuffer::alloc`.
pub fn i_framebuffer_alloc_base(
    this: &(impl IFramebuffer + ?Sized),
    w: i32,
    h: i32,
    format: DrmFormatCode,
) -> bool {
    rassert!(
        w > 0 && h > 0,
        "cannot alloc a FB with negative / zero size! (attempted {}x{})",
        w,
        h
    );

    let base = this.framebuffer_base();
    let size_changed = base.size.get() != Vector2D::new(w as f64, h as f64);
    let format_changed = format != base.drm_format.get();

    if base.fb_allocated.get() && !size_changed && !format_changed {
        return true;
    }

    if size_changed || format_changed {
        base.tex.reset();
    }

    base.size.set(Vector2D::new(w as f64, h as f64));
    base.drm_format.set(format);
    let allocated = this.internal_alloc(w, h, format);
    this.framebuffer_base().fb_allocated.set(allocated);
    allocated
}

/// The iframebuffer.
pub trait IFramebuffer: Castable {
    /// The embedded data members.
    fn framebuffer_base(&self) -> &FramebufferBase;

    fn alloc(&self, w: i32, h: i32, format: DrmFormatCode) -> bool {
        i_framebuffer_alloc_base(self, w, h, format)
    }

    fn release(&self);

    fn read_pixels(
        &self,
        buffer: CompositorBufferReference,
        offset_x: u32,
        offset_y: u32,
        width: u32,
        height: u32,
    ) -> bool;

    fn bind(&self);

    /// Whether the framebuffer is allocated. Not meant to be overridden.
    fn is_allocated(&self) -> bool {
        let base = self.framebuffer_base();
        base.fb_allocated.get() && base.tex.valid()
    }

    /// The colour texture. Not meant to be overridden.
    fn get_texture(&self) -> Sp<dyn ITexture> {
        self.framebuffer_base().tex.get()
    }

    /// The mirror texture. Not meant to be overridden.
    fn get_mirror_texture(&self) -> Sp<dyn ITexture> {
        self.framebuffer_base().mirror_tex.get()
    }

    /// The stencil texture. Not meant to be overridden.
    fn get_stencil_tex(&self) -> Sp<dyn ITexture> {
        self.framebuffer_base().stencil_tex.get()
    }

    /// Enables the mirror with the texture `tex`. Not meant to be overridden.
    fn enable_mirror(&self, tex: Sp<dyn ITexture>) {
        let base = self.framebuffer_base();
        if !tex.valid() || tex == base.mirror_tex.get() {
            return;
        }
        base.mirror_tex.set(tex);
        let size = base.size.get();
        let allocated = self.internal_alloc(size.x as i32, size.y as i32, base.drm_format.get());
        self.framebuffer_base().fb_allocated.set(allocated);
    }

    /// Disables the mirror. Not meant to be overridden.
    fn disable_mirror(&self) {
        let base = self.framebuffer_base();
        if base.mirror_tex.valid() {
            base.mirror_tex.reset();
            let size = base.size.get();
            let allocated =
                self.internal_alloc(size.x as i32, size.y as i32, base.drm_format.get());
            self.framebuffer_base().fb_allocated.set(allocated);
        }
    }

    /// The image description. Not meant to be overridden.
    fn image_description(&self) -> PImageDescription {
        let base = self.framebuffer_base();
        let tex = base.tex.get();
        if tex.valid() {
            tex.texture_base().image_description.get()
        } else {
            base.image_description.get()
        }
    }

    /// Sets the image description. Not meant to be overridden.
    fn set_image_description(&self, desc: PImageDescription) {
        let base = self.framebuffer_base();
        base.image_description.set(desc.clone());
        let tex = base.tex.get();
        if tex.valid() {
            tex.texture_base().image_description.set(desc);
        } else {
            log!(Trace, "CM: FIXME no framebuffer texture");
        }
    }

    fn add_stencil(&self, tex: Sp<dyn ITexture>);

    fn internal_alloc(&self, w: i32, h: i32, format: DrmFormatCode) -> bool;
}

/// `DRM_FORMAT_ARGB8888`: `alloc`'s default format, written at the call
/// sites.
pub const DEFAULT_ALLOC_FORMAT: DrmFormatCode = DRM_FORMAT_ARGB8888;
