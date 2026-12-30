// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md.
// `STFRange` and `SCMSettings` are data-only (helpers' colour conversion
// carries them).
//
// The render modifications are a vector of `RenderModif`, an enum that carries each type's value (a float or a vector) (docs/CONVENTIONS.md section 3).
// `RenderModifData::apply_to_box`, `apply_to_region` and `combined_scale` are pure arithmetic and live here, with the type (unit render-core).
// The asset paths' data root is the compile-time environment variable `HYPERWM_DATAROOTDIR` when set (packaging), then the two fixed system paths.

use crate::helpers::cm::color_management::TransferFunction;

/// The tf range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TfRange {
    pub min: f32,
    pub max: f32,
}

impl Default for TfRange {
    fn default() -> Self {
        Self {
            min: 0.0,
            max: 80.0,
        }
    }
}

/// The cm settings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CmSettings {
    pub source_tf: TransferFunction,
    pub target_tf: TransferFunction,
    pub src_tf_range: TfRange,
    pub dst_tf_range: TfRange,
    pub src_ref_luminance: f32,
    pub dst_ref_luminance: f32,
    pub convert_matrix: [[f64; 3]; 3],

    pub needs_tonemap: bool,
    /// 0 off, 1 on (Reinhard), 2 clamp, 3 limited, 4 BT.2390 EETF
    /// (`render:cm_tonemap`, the window rule `tonemap`; docs/PICTURE.md).
    pub tonemap_mode: i32,
    pub max_luminance: f32,
    pub dst_max_luminance: f32,
    pub dst_primaries2_xyz: [[f64; 3]; 3],
    pub needs_sdr_mod: bool,
    pub sdr_saturation: f32,
    pub sdr_brightness_multiplier: f32,
}

impl Default for CmSettings {
    fn default() -> Self {
        Self {
            source_tf: TransferFunction::Gamma22,
            target_tf: TransferFunction::Gamma22,
            src_tf_range: TfRange::default(),
            dst_tf_range: TfRange::default(),
            src_ref_luminance: 80.0,
            dst_ref_luminance: 80.0,
            convert_matrix: [[0.0; 3]; 3],
            needs_tonemap: false,
            tonemap_mode: 1,
            max_luminance: 80.0,
            dst_max_luminance: 80.0,
            dst_primaries2_xyz: [[0.0; 3]; 3],
            needs_sdr_mod: false,
            sdr_saturation: 1.0,
            sdr_brightness_multiplier: 1.0,
        }
    }
}

// ------------------------------------------------------------------------- //
// The rest of the render types (fleet Picture and tools' architect, docs/PICTURE.md).

use hyperwm_utils::math::{CBox, Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Sp, Wp};

use crate::desktop::desktop_types::{LayerSurfaceSp, MonitorWp, WindowSp, WindowWp};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::framebuffer::IFramebuffer;
use crate::render::scene_resources::SceneResources;

/// Where assets (`hyperwm/...`) are looked up.
pub fn asset_paths() -> Vec<&'static str> {
    let mut paths = Vec::new();
    if let Some(dir) = option_env!("HYPERWM_DATAROOTDIR") {
        paths.push(dir);
    }
    paths.push("/usr/share");
    paths.push("/usr/local/share");
    paths
}

/// The damage tracking modes.
#[repr(i8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DamageTrackingModes {
    Invalid = -1,
    None = 0,
    Monitor,
    Full,
}

/// The render pass mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderPassMode {
    #[default]
    All = 0,
    Main,
    Popup,
}

/// The render mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderMode {
    #[default]
    Normal = 0,
    FullFake = 1,
    ToBuffer = 2,
    ToBufferReadOnly = 3,
}

/// The render options.
#[derive(Clone)]
pub struct RenderOptions {
    pub mouse_zoom_factor: f32,
    pub mouse_zoom_use_mouse: bool,
    pub use_nearest_neighbor: bool,
    pub scene_resources: Sp<SceneResources>,
}

impl Default for RenderOptions {
    fn default() -> Self {
        RenderOptions {
            mouse_zoom_factor: 1.0,
            mouse_zoom_use_mouse: true,
            use_nearest_neighbor: false,
            scene_resources: Sp::null(),
        }
    }
}

/// The render result.
#[derive(Clone, Debug, Default)]
pub struct RenderResult {
    /// Damage after finalization, before the output transform.
    pub final_damage: Region,
}

/// The render workspace until data.
#[derive(Clone, Default)]
pub struct RenderWorkspaceUntilData {
    pub ls: LayerSurfaceSp,
    pub w: WindowSp,
}

/// The render projection type.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RenderProjectionType {
    #[default]
    Monitor,
    Output,
    Fb,
    Export,
}

/// A render modification type with its value (see the note at the top of the file).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RenderModif {
    /// `RMOD_TYPE_SCALE`: scale by a float.
    Scale(f32),
    /// `RMOD_TYPE_SCALECENTER`: scale by a float from the center.
    ScaleCenter(f32),
    /// `RMOD_TYPE_TRANSLATE`: translate by a vector.
    Translate(Vector2D),
    /// `RMOD_TYPE_ROTATE`: rotate by a float in rad from top left.
    Rotate(f32),
    /// `RMOD_TYPE_ROTATECENTER`: rotate by a float in rad from center.
    RotateCenter(f32),
}

/// The render modif data.
#[derive(Clone, Debug, PartialEq)]
pub struct RenderModifData {
    pub modifs: Vec<RenderModif>,
    pub enabled: bool,
}

impl Default for RenderModifData {
    fn default() -> Self {
        RenderModifData {
            modifs: Vec::new(),
            enabled: true,
        }
    }
}

impl RenderModifData {
    pub fn apply_to_box(&self, box_: &mut CBox) {
        if !self.enabled {
            return;
        }

        for modif in &self.modifs {
            match *modif {
                RenderModif::Scale(val) => {
                    box_.scale(val as f64);
                }
                RenderModif::ScaleCenter(val) => {
                    box_.scale_from_center(val as f64);
                }
                RenderModif::Translate(val) => {
                    box_.translate(&val);
                }
                RenderModif::Rotate(val) => box_.rot += val as f64,
                RenderModif::RotateCenter(theta) => {
                    let cos = (theta as f64).cos();
                    let sin = (theta as f64).sin();
                    box_.rot += theta as f64;
                    let oldpos = box_.pos();
                    box_.x = oldpos.x * cos - oldpos.y * sin;
                    box_.y = oldpos.y * cos + oldpos.x * sin;
                }
            }
        }
    }

    pub fn apply_to_region(&self, rg: &mut Region) {
        if !self.enabled {
            return;
        }

        for modif in &self.modifs {
            match *modif {
                RenderModif::Scale(val) => {
                    rg.scale(val);
                }
                RenderModif::ScaleCenter(val) => {
                    rg.scale(val);
                }
                RenderModif::Translate(val) => {
                    rg.translate(&val);
                }
                RenderModif::Rotate(_) /* TODO */ | RenderModif::RotateCenter(_) => {}
            }
        }
    }

    pub fn combined_scale(&self) -> f32 {
        if !self.enabled {
            return 1.0;
        }

        let mut scale = 1.0f32;
        for modif in &self.modifs {
            if let RenderModif::Scale(val) = *modif {
                scale *= val;
            }
        }
        scale
    }
}

/// The render data.
#[derive(Clone)]
pub struct RenderData {
    // can be private
    pub target_projection: Mat3x3,

    // used by public
    pub fb_size: Vector2D,
    pub monitor: MonitorWp,

    pub projection_type: RenderProjectionType,

    /// current rendering to
    pub current_fb: Sp<dyn IFramebuffer>,
    /// main to render to
    pub main_fb: Sp<dyn IFramebuffer>,
    /// out to render to (if offloaded, etc)
    pub out_fb: Sp<dyn IFramebuffer>,

    pub damage: Region,
    /// damage used for final off -> main
    pub final_damage: Region,

    pub render_modif: RenderModifData,
    pub mouse_zoom_factor: f32,
    /// true by default
    pub mouse_zoom_use_mouse: bool,
    pub use_nearest_neighbor: bool,
    pub block_screen_shader: bool,

    pub primary_surface_uv_top_left: Vector2D,
    pub primary_surface_uv_bottom_right: Vector2D,

    // TODO remove and pass directly
    /// scaled coordinates
    pub clip_box: CBox,
    pub current_window: WindowWp,
    pub surface: Wp<WlSurfaceResource>,

    pub transform_damage: bool,
    pub no_simplify: bool,
    pub rendering_transformed_source: bool,
}

impl Default for RenderData {
    fn default() -> Self {
        RenderData {
            target_projection: Mat3x3::default(),
            fb_size: Vector2D::new(-1.0, -1.0),
            monitor: Wp::null(),
            projection_type: RenderProjectionType::Monitor,
            current_fb: Sp::null(),
            main_fb: Sp::null(),
            out_fb: Sp::null(),
            damage: Region::default(),
            final_damage: Region::default(),
            render_modif: RenderModifData::default(),
            mouse_zoom_factor: 1.0,
            mouse_zoom_use_mouse: true,
            use_nearest_neighbor: false,
            block_screen_shader: false,
            primary_surface_uv_top_left: Vector2D::new(-1.0, -1.0),
            primary_surface_uv_bottom_right: Vector2D::new(-1.0, -1.0),
            clip_box: CBox::default(),
            current_window: Wp::null(),
            surface: Wp::null(),
            transform_damage: true,
            no_simplify: false,
            rendering_transformed_source: false,
        }
    }
}
