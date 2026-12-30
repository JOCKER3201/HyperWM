// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md (the
// base); render-vulkan implements it (`render::vk::vk_texture`).
//
// The data members of `ITexture` live in `TextureBase`, embedded by each implementation (docs/CONVENTIONS.md, section 6); the constructors for pixel data and for a 3D LUT are `TextureBase::with_pixels` and `TextureBase::with_lut3d`.
// There are no GL texture parameters or filter members: on Vulkan the sampler is chosen per draw (`use_nearest_neighbor` in the render data selects it).
// `allocate` defaults to the no-op of a texture without storage (the textures earlier fleets' tests define never allocate).

use hyperwm_utils::math::{Region, Transform, Vector2D};
use hyperwm_utils::memory::{Castable, Mut};

/// The texture type.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureType {
    /// `TEXTURE_INVALID`.
    Invalid = -1,
    /// `TEXTURE_RGBA`: 4 channels.
    #[default]
    Rgba = 0,
    /// `TEXTURE_RGBX`: discard A.
    Rgbx,
    /// `TEXTURE_3D_LUT`.
    Lut3d,
    /// `TEXTURE_EXTERNAL`: an imported image.
    External,
}

/// The itexture.
pub trait ITexture: Castable {
    /// The embedded data members (`TextureBase`).
    fn texture_base(&self) -> &TextureBase;

    fn update(&self, drm_format: u32, pixels: *mut u8, stride: u32, damage: &Region);

    fn ok(&self) -> bool {
        false
    }

    /// Whether this is dma.
    fn is_dma(&self) -> bool {
        false
    }

    fn allocate(&self, size: &Vector2D, drm_format: u32) {
        let _ = (size, drm_format);
    }

    fn bind(&self) {}

    fn unbind(&self) {}

    /// The kept copy of the pixel data. Not meant to be overridden.
    fn data_copy(&self) -> Vec<u8> {
        self.texture_base().data_copy.get()
    }
}

/// The data members of `ITexture`.
pub struct TextureBase {
    /// The type.
    pub type_: Mut<TextureType>,
    /// The size.
    pub size: Mut<Vector2D>,
    /// The transform.
    pub transform: Mut<Transform>,
    /// The opaque.
    pub opaque: Mut<bool>,
    /// The drm format.
    pub drm_format: Mut<u32>,
    /// The is synchronous.
    pub is_synchronous: Mut<bool>,
    /// The image description.
    pub image_description: Mut<crate::helpers::cm::color_management::PImageDescription>,
    /// The keep data copy.
    pub keep_data_copy: Mut<bool>,
    /// The data copy.
    pub data_copy: Mut<Vec<u8>>,
}

impl Default for TextureBase {
    fn default() -> Self {
        TextureBase {
            type_: Mut::new(TextureType::Rgba),
            size: Mut::new(Vector2D::default()),
            transform: Mut::new(Transform::Normal),
            opaque: Mut::new(false),
            drm_format: Mut::new(0),
            is_synchronous: Mut::new(false),
            image_description: Mut::new(Default::default()),
            keep_data_copy: Mut::new(false),
            data_copy: Mut::new(Vec::new()),
        }
    }
}

impl TextureBase {
    /// `ITexture(drmFormat, pixels, stride, size, keepDataCopy = false,
    /// opaque = false)`: a kept copy is the first `stride * size.y` bytes of
    /// `pixels` (all of them when shorter).
    // `pixels` is a slice; the copy of `stride * size.y` bytes is a bounded copy.
    pub fn with_pixels(
        drm_format: u32,
        pixels: &[u8],
        stride: u32,
        size: &Vector2D,
        keep_data_copy: bool,
        opaque: bool,
    ) -> TextureBase {
        let base = TextureBase {
            size: Mut::new(*size),
            opaque: Mut::new(opaque),
            drm_format: Mut::new(drm_format),
            keep_data_copy: Mut::new(keep_data_copy),
            ..TextureBase::default()
        };
        if keep_data_copy && stride != 0 && !pixels.is_empty() {
            let len = (stride as usize * size.y.max(0.0) as usize).min(pixels.len());
            base.data_copy.set(pixels[..len].to_vec());
        }
        base
    }

    pub fn with_lut3d(lut3d: &[f32], n: usize) -> TextureBase {
        let _ = n;
        TextureBase {
            type_: Mut::new(TextureType::Lut3d),
            size: Mut::new(Vector2D::new((lut3d.len() / 3) as f64, 1.0)),
            is_synchronous: Mut::new(true),
            ..TextureBase::default()
        }
    }
}
