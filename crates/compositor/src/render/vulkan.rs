// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md. The
// public interface is the architect's contract with the drawing units
// (decorations, blur, overlays, the overview's pass element, capture, the
// embedded shell's elements).
//
// `VulkanImpl` (global `G_VULKAN`) is the drawing backend on hyperwm-vulkan: the primitives (begin, end, rects, textures, meshes, shadows, glows, borders, mattes, the final blit with colour management and the screen shader) are drawn with pipelines, descriptor sets and dynamic rendering (docs/PICTURE.md section "The renderer").
// There is no graphics display or context: the device is a hyperwm-vulkan `Context` for the backend's DRM node (lavapipe on the headless backend in tests); dmabufs are imported as hyperwm-vulkan images; the release fence is a semaphore exported as a sync_file (`VkSync`).
// Vulkan records: draws are recorded into the current recording's command buffer (one frame slot of a small ring, each with its fence, uniform ring, descriptor pool and the resources its commands use) and submitted where an immediate API would flush or finish: `end_render`, a sync fd, a read-back, teardown. Render pass instances begin at the first draw on a bound framebuffer and end when another is bound or an image needs a barrier, so a texture rendered and then sampled in one frame gets its layout transition.
// The recording state holds what an immediate API would cache: pipelines are chosen per draw by blend mode, colour mask, attachment formats and stencil, the bound framebuffer and viewport are kept, and the binding guard is `FramebufferBindingGuard`.
// `draw_effect` and `clear` are the entry points through which the blur materials and the overview draw.
// The DRM formats and modifiers come from asking hyperwm-vulkan which modifiers the device samples; DRM_FORMAT_MOD_INVALID (an implicit modifier) is not offered, because Vulkan imports dmabufs with explicit modifiers only.
// `debug:gl_debugging` and the graphics reset status map onto hyperwm-vulkan's validation and VK_ERROR_DEVICE_LOST (a lost device aborts with a message at submission).

use std::any::Any;
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::fd::OwnedFd;
use std::rc::Rc;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Mat3x3, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::os::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_vulkan::pipeline::{DescriptorPool, SamplerDesc, StencilState, UniformRing};
use hyperwm_vulkan::{Context, ContextOptions, vk};

use crate::config::shared::complex::complex_data_types::GradientValueData;
use crate::desktop::desktop_types::{LayerSurfaceWp, MonitorSp, MonitorWp, WindowWp};
use crate::helpers::cm::color_management::{
    PImageDescription, TransferFunction, get_default_image_description,
};
use crate::helpers::color::ColorRgba;
use crate::helpers::deformable_mesh::MeshRenderVertex;
use crate::helpers::format::DrmFormatCode;
use crate::helpers::math::math::{invert_transform, transform_from_wl};
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::rassert;
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::pass::tex_pass_element::{
    DISCARD_ALPHA, DISCARD_OPAQUE, MotionBlurData, WRAP_CLAMP_TO_EDGE, WRAP_REPEAT,
};
use crate::render::renderbuffer::IRenderbuffer;
use crate::render::renderer::G_RENDERER;
use crate::render::shader::{PipelineKey, PreparedShaders, Shader, VertexKind};
use crate::render::shader_loader::{
    FragShader, SH_FEAT_ALT_TONEMAP, SH_FEAT_BLUR, SH_FEAT_BLUR_ALPHA_MASK, SH_FEAT_BLUR_MATTE,
    SH_FEAT_BLUR_PROPORTIONAL, SH_FEAT_CM, SH_FEAT_DISCARD, SH_FEAT_ICC, SH_FEAT_MIRROR,
    SH_FEAT_MOTION_BLUR, SH_FEAT_RGBA, SH_FEAT_ROUNDING, SH_FEAT_SDR_MOD, SH_FEAT_TINT,
    SH_FEAT_TONEMAP, ShaderFeatureFlags, ShaderVariant,
};
use crate::render::sync_fd_manager::{ISyncFdManager, SyncFdManagerBase};
use crate::render::texture::ITexture;
use crate::render::types::{CmSettings, RenderMode, RenderProjectionType};
use crate::render::vk::shader_layouts::{
    BorderParams, GlowParams, QUAD_ROUNDING, QuadParams, SURFACE_BLUR, SURFACE_BLUR_ALPHA_MASK,
    SURFACE_BLUR_MATTE, SURFACE_BLUR_PROPORTIONAL, SURFACE_DISCARD_ALPHA, SURFACE_DISCARD_OPAQUE,
    SURFACE_MOTION_BLUR, SURFACE_RGBA, SURFACE_ROUNDING, SURFACE_STRAIGHT_ALPHA, SURFACE_TINT,
    ShadowParams, Std140Block, SurfaceParams, TexPush,
};
use crate::render::vk::vk_framebuffer::{ATTACHMENT_DEPTH_STENCIL, VkFramebuffer};
use crate::render::vk::vk_texture::{ImageRes, TextureType, VkTexture, texture_res};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The box's UV rectangle in a texture of that size.
pub fn resolve_blur_uv(destination_box: &CBox, texture_size: &Vector2D) -> CBox {
    if texture_size.x <= 0.0 || texture_size.y <= 0.0 {
        return CBox::default();
    }

    CBox::new(
        destination_box.x / texture_size.x,
        destination_box.y / texture_size.y,
        destination_box.w / texture_size.x,
        destination_box.h / texture_size.y,
    )
}

/// The mirror's second attachment when the monitor needs an unmodified copy and the current
/// framebuffer has one.
pub(crate) fn global_features(ctx: &RenderContext) -> ShaderFeatureFlags {
    let (monitor, current_fb) = {
        let data = ctx.data.borrow();
        (data.monitor.clone(), data.current_fb.clone())
    };
    match monitor.try_pin() {
        Some(m)
            if m.needs_unmodified_copy()
                && current_fb.valid()
                && current_fb.get_mirror_texture().valid() =>
        {
            SH_FEAT_MIRROR
        }
        _ => 0,
    }
}

/// An integer option.
fn config_int(name: &str) -> i64 {
    ConfigValue::<Integer>::new(name).get()
}

/// A float option.
fn config_float(name: &str) -> f32 {
    ConfigValue::<Float>::new(name).get()
}

/// The rect render data.
#[derive(Clone)]
pub struct RectRenderData {
    pub damage: Option<Region>,
    pub round: i32,
    pub rounding_power: f32,
    pub blur: bool,
    pub blur_a: f32,
    pub xray: bool,
    pub blur_pattern_box: Option<CBox>,
    pub blur_owner: WindowWp,
    pub workspace_presentation: WindowRenderPresentation,
}

impl Default for RectRenderData {
    fn default() -> Self {
        RectRenderData {
            damage: None,
            round: 0,
            rounding_power: 2.0,
            blur: false,
            blur_a: 1.0,
            xray: false,
            blur_pattern_box: None,
            blur_owner: WindowWp::null(),
            workspace_presentation: WindowRenderPresentation::default(),
        }
    }
}

/// The texture render data.
#[derive(Clone)]
pub struct TextureRenderData {
    pub blur: bool,
    pub force_blur_blend: bool,
    pub blur_a: f32,
    pub overall_a: f32,
    pub block_blur_optimization: bool,
    pub blurred_bg: Sp<dyn ITexture>,
    pub blur_alpha_matte: Sp<dyn ITexture>,
    pub damage: Option<Region>,
    pub surface: Sp<WlSurfaceResource>,
    pub a: f32,
    pub round: i32,
    pub rounding_power: f32,
    pub blur_proportional: bool,
    pub discard_active: bool,
    pub allow_custom_uv: bool,
    pub allow_dim: bool,
    /// Unused.
    pub no_aa: bool,
    pub wrap_x: u8,
    pub wrap_y: u8,
    pub cm_back_to_srgb: bool,
    pub final_monitor_cm: bool,
    pub discard_mode: u8,
    pub discard_opacity: f32,
    pub clip_region: Region,
    pub current_ls: LayerSurfaceWp,
    pub primary_surface_uv_top_left: Vector2D,
    pub primary_surface_uv_bottom_right: Vector2D,
    pub motion_blur: MotionBlurData,
}

impl Default for TextureRenderData {
    fn default() -> Self {
        TextureRenderData {
            blur: false,
            force_blur_blend: false,
            blur_a: 1.0,
            overall_a: 1.0,
            block_blur_optimization: false,
            blurred_bg: Sp::null(),
            blur_alpha_matte: Sp::null(),
            damage: None,
            surface: Sp::null(),
            a: 1.0,
            round: 0,
            rounding_power: 2.0,
            blur_proportional: false,
            discard_active: false,
            allow_custom_uv: false,
            allow_dim: true,
            no_aa: false,
            wrap_x: WRAP_CLAMP_TO_EDGE,
            wrap_y: WRAP_CLAMP_TO_EDGE,
            cm_back_to_srgb: false,
            final_monitor_cm: false,
            discard_mode: DISCARD_OPAQUE,
            discard_opacity: 0.0,
            clip_region: Region::default(),
            current_ls: LayerSurfaceWp::null(),
            primary_surface_uv_top_left: Vector2D::new(-1.0, -1.0),
            primary_surface_uv_bottom_right: Vector2D::new(-1.0, -1.0),
            motion_blur: MotionBlurData::default(),
        }
    }
}

/// The border render data.
#[derive(Clone, Copy, Debug)]
pub struct BorderRenderData {
    pub round: i32,
    pub rounding_power: f32,
    pub border_size: i32,
    pub a: f32,
    /// -1: use `round`.
    pub outer_round: i32,
}

impl Default for BorderRenderData {
    fn default() -> Self {
        BorderRenderData {
            round: 0,
            rounding_power: 2.0,
            border_size: 1,
            a: 1.0,
            outer_round: -1,
        }
    }
}

/// How a draw blends into its target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BlendMode {
    /// Blending off (the source replaces the target).
    None,
    /// Premultiplied over.
    #[default]
    Premultiplied,
}

/// The main sampler of a draw: filter and wrap modes (the nearest-neighbour flag and
/// the wrap modes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SamplerState {
    pub nearest: bool,
    pub wrap_x: u8,
    pub wrap_y: u8,
}

impl SamplerState {
    /// The sampler description (the wrap modes and the filters), sampling
    /// `levels` mip levels.
    pub(crate) fn desc(&self, levels: u32) -> SamplerDesc {
        let wrap = |mode: u8| {
            if mode == WRAP_REPEAT {
                vk::SamplerAddressMode::REPEAT
            } else {
                rassert!(mode == WRAP_CLAMP_TO_EDGE, "Invalid wrap mode");
                vk::SamplerAddressMode::CLAMP_TO_EDGE
            }
        };
        let filter = if self.nearest {
            vk::Filter::NEAREST
        } else {
            vk::Filter::LINEAR
        };
        SamplerDesc {
            filter,
            mipmap_mode: if self.nearest || levels <= 1 {
                vk::SamplerMipmapMode::NEAREST
            } else {
                vk::SamplerMipmapMode::LINEAR
            },
            address_u: wrap(self.wrap_x),
            address_v: wrap(self.wrap_y),
            address_w: vk::SamplerAddressMode::CLAMP_TO_EDGE,
            max_lod: levels.saturating_sub(1),
        }
    }
}

/// The colour management of a draw: the settings `get_cm_settings` computed
/// (written into `CmUniforms`) and the ICC LUT when the target has one.
#[derive(Clone, Default)]
pub struct CmDraw {
    pub settings: CmSettings,
    pub icc_lut: Sp<dyn ITexture>,
}

/// One draw of a fragment program over a box (HyperWM): what the blur
/// materials and the overview's pass element draw with, in place of
/// direct draw calls. The box is projected with the context's
/// projection (`project_box_to_target`) and drawn once per damage rectangle
/// with that rectangle as scissor, into the context's current framebuffer.
#[derive(Clone)]
pub struct EffectDraw<'a> {
    pub shader: FragShader,
    pub variant: ShaderVariant,
    /// The program's parameter block (render::vk::shader_layouts,
    /// `Std140Block::as_bytes`); empty for programs without one.
    pub params: &'a [u8],
    /// `DRAW_TEX0_BINDING` to `DRAW_TEX3_BINDING`; null binds a dummy.
    pub textures: [Sp<dyn ITexture>; 4],
    pub sampler: SamplerState,
    pub cm: Option<CmDraw>,
    pub box_: CBox,
    /// The custom UVs (u0, v0, u1, v1); `None` is (0, 0, 1, 1).
    pub uv_rect: Option<[f32; 4]>,
    /// The color (premultiplied).
    pub color: [f32; 4],
    pub blend: BlendMode,
}

// ------------------------------------------------------------------------- //
// The recording machinery (see the notes at the top of the file).

/// The most frames recorded but not yet finished by the GPU.
const FRAME_SLOTS_MAX: usize = 8;
/// The uniform bytes one frame slot holds.
const UNIFORM_RING_SIZE: u64 = 4 << 20;
/// The descriptor sets one frame slot holds (two per draw).
const DESCRIPTOR_SETS_PER_SLOT: u32 = 8192;
/// The resources a recording holds before uploads submit it.
const RECORDING_KEEP_LIMIT: usize = 512;
/// The smallest uniform range bound (a block the program does not read).
const MIN_UNIFORM_RANGE: u64 = 16;

/// The attachments a render pass instance draws into (a framebuffer's
/// colour texture, its mirror and its stencil, or an output buffer).
#[derive(Clone)]
pub struct RenderTarget {
    pub(crate) colors: Vec<Rc<ImageRes>>,
    pub(crate) stencil: Option<Rc<ImageRes>>,
}

impl RenderTarget {
    pub(crate) fn new(colors: Vec<Rc<ImageRes>>, stencil: Option<Rc<ImageRes>>) -> RenderTarget {
        RenderTarget { colors, stencil }
    }

    /// The attachment size.
    pub fn extent(&self) -> vk::Extent2D {
        self.colors[0].extent
    }

    fn same(&self, other: &RenderTarget) -> bool {
        self.colors.len() == other.colors.len()
            && self
                .colors
                .iter()
                .zip(&other.colors)
                .all(|(a, b)| Rc::ptr_eq(a, b))
            && match (&self.stencil, &other.stencil) {
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                (None, None) => true,
                _ => false,
            }
    }

    fn contains(&self, res: &Rc<ImageRes>) -> bool {
        self.colors.iter().any(|c| Rc::ptr_eq(c, res))
            || self.stencil.as_ref().is_some_and(|s| Rc::ptr_eq(s, res))
    }

    fn color_formats(&self) -> ([vk::Format; 2], u8) {
        let mut formats = [vk::Format::UNDEFINED; 2];
        for (i, c) in self.colors.iter().take(2).enumerate() {
            formats[i] = c.format;
        }
        (formats, self.colors.len().min(2) as u8)
    }

    fn ds_format(&self) -> vk::Format {
        self.stencil
            .as_ref()
            .map_or(vk::Format::UNDEFINED, |s| s.format)
    }
}

/// One slot of the ring of recordings.
struct FrameSlot {
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    pending: bool,
    uniforms: UniformRing,
    descriptors: DescriptorPool,
    keep: Vec<Rc<dyn Any>>,
}

/// The recording in progress.
struct Recording {
    slot: usize,
    pass: Option<RenderTarget>,
    acquired: Vec<Rc<ImageRes>>,
    waits: Vec<(vk::Semaphore, u64)>,
}

/// A draw whose pipeline, descriptors and push constants are recorded; each
/// [`VulkanImpl::draw_arrays`] adds one draw with the current scissor.
pub(crate) struct PreparedDraw {
    vertex_count: u32,
}

/// What a draw binds (everything but the target, which is the bound
/// framebuffer).
pub(crate) struct DrawInput<'a> {
    pub shader: Rc<Shader>,
    pub vertex: VertexKind,
    /// Whether the program writes the mirror's second attachment.
    pub mirror: bool,
    pub params: &'a [u8],
    pub textures: [Option<Rc<ImageRes>>; 4],
    pub sampler: SamplerState,
    pub cm: Option<CmBlock>,
    pub push: TexPush,
    pub mesh: Option<&'a [MeshRenderVertex]>,
    /// The blend override of an effect (`None`: the GL blend state).
    pub blend: Option<bool>,
}

/// `TexPush` from a projection (the row-major matrix becomes GLSL's columns), a colour and
/// the custom UVs.
pub(crate) fn tex_push(matrix: &Mat3x3, color: [f32; 4], uv_rect: [f32; 4]) -> TexPush {
    let m = matrix.get_matrix();
    TexPush {
        proj: [
            [m[0], m[3], m[6], 0.0],
            [m[1], m[4], m[7], 0.0],
            [m[2], m[5], m[8], 0.0],
        ],
        color,
        uv_rect,
    }
}

/// The default UV rectangle: the whole texture.
pub(crate) const FULL_UV: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// The renderer's settings for CM as hyperwm-vulkan's block wants them.
fn vk_cm_settings(settings: &CmSettings) -> hyperwm_vulkan::cm::CmSettings {
    let tf = |t: TransferFunction| hyperwm_vulkan::cm::TransferFunction::from_raw(t as i32);
    hyperwm_vulkan::cm::CmSettings {
        source_tf: tf(settings.source_tf),
        target_tf: tf(settings.target_tf),
        src_tf_range: hyperwm_vulkan::cm::TfRange {
            min: settings.src_tf_range.min,
            max: settings.src_tf_range.max,
        },
        dst_tf_range: hyperwm_vulkan::cm::TfRange {
            min: settings.dst_tf_range.min,
            max: settings.dst_tf_range.max,
        },
        src_ref_luminance: settings.src_ref_luminance,
        dst_ref_luminance: settings.dst_ref_luminance,
        convert_matrix: settings.convert_matrix,
        needs_tonemap: settings.needs_tonemap,
        tonemap_mode: settings.tonemap_mode,
        max_luminance: settings.max_luminance,
        dst_max_luminance: settings.dst_max_luminance,
        dst_primaries_2_xyz: settings.dst_primaries2_xyz,
        needs_sdr_mod: settings.needs_sdr_mod,
        sdr_saturation: settings.sdr_saturation,
        sdr_brightness_multiplier: settings.sdr_brightness_multiplier,
    }
}

/// A colour-management block that leaves a colour as it is: sRGB both ways,
/// equal ranges, identity matrices, no SDR saturation or brightness change
/// (the decorations' block while colour management is off).
fn identity_cm_uniforms() -> hyperwm_vulkan::cm::CmUniforms {
    const IDENTITY: [[f32; 4]; 3] = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    hyperwm_vulkan::cm::CmUniforms {
        src_tf_range: [0.0, 1.0],
        dst_tf_range: [0.0, 1.0],
        sdr_saturation: 1.0,
        sdr_brightness_multiplier: 1.0,
        source_tf: TransferFunction::Srgb as i32,
        target_tf: TransferFunction::Srgb as i32,
        convert_matrix: IDENTITY,
        target_primaries_xyz: IDENTITY,
        ..Default::default()
    }
}

fn queue_error(err: String) {
    if let Some(o) = crate::error_overlay::overlay::overlay().try_pin() {
        o.queue_error(err);
    }
}

/// The CM block of a draw and the ICC LUT it binds.
type CmBlock = (hyperwm_vulkan::cm::CmUniforms, Option<Rc<ImageRes>>);

/// What `render_to_fb_internal` chose: the program, its block, the CM and
/// whether the program writes the mirror.
type SurfaceDraw = (Rc<Shader>, SurfaceParams, Option<CmBlock>, bool);

/// `POINTER_PRESSED_HISTORY_LENGTH`.
pub const POINTER_PRESSED_HISTORY_LENGTH: usize = 32;

/// The pointer press history the final screen shader reads.
#[derive(Default)]
struct PressedHistory {
    timers: Vec<std::time::Instant>,
    positions: Vec<Vector2D>,
    killed: i32,
    touched: i32,
}

/// The screen shader of the final pass.
struct ScreenShader {
    shader: Rc<Shader>,
    compiled: crate::render::screen_shader::CompiledScreenShader,
}

/// Restores the bound framebuffer and the viewport when dropped.
pub struct FramebufferBindingGuard {
    bound: Wp<VkFramebuffer>,
    bound_target: Option<RenderTarget>,
    viewport: (i32, i32, i32, i32),
}

impl Drop for FramebufferBindingGuard {
    fn drop(&mut self) {
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.bound.set(self.bound.clone());
            *vkimpl.bound_target.borrow_mut() = self.bound_target.take();
            let (x, y, w, h) = self.viewport;
            vkimpl.set_viewport(x, y, w, h);
        }
    }
}

/// On Vulkan.
pub struct VulkanImpl {
    context: Context,
    pool: hyperwm_vulkan::CommandPool,
    cm_set_layout: vk::DescriptorSetLayout,
    draw_set_layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    frames: RefCell<Vec<FrameSlot>>,
    rec: RefCell<Option<Recording>>,
    samplers: RefCell<HashMap<SamplerDesc, vk::Sampler>>,
    dummy_2d: Rc<ImageRes>,
    dummy_3d: Rc<ImageRes>,

    /// The shaders initialized.
    pub shaders_initialized: Mut<bool>,
    /// The shaders.
    pub shaders: Mut<Option<Rc<PreparedShaders>>>,

    /// The monitor bgf bs.
    pub monitor_bg_fbs: RefCell<Vec<(MonitorWp, Sp<dyn IFramebuffer>)>>,

    /// The bound framebuffer.
    bound: Mut<Wp<VkFramebuffer>>,
    /// The bound target when it is not a framebuffer object of ours (a
    /// renderbuffer's fb resolves through `bound` too; this is for targets
    /// bound by value).
    bound_target: RefCell<Option<RenderTarget>>,
    /// The last viewport.
    viewport: Mut<(i32, i32, i32, i32)>,
    /// The scissor box (`GL_SCISSOR_TEST` on), in target pixels.
    scissor_box: Mut<Option<CBox>>,
    /// The blend.
    blend: Mut<bool>,
    /// For every channel.
    color_mask: Mut<bool>,
    /// The stencil state (`GL_STENCIL_TEST`, `glStencilFunc`, ...).
    stencil: Mut<StencilState>,

    drm_formats: Vec<DrmFormat>,
    has_modifiers: bool,
    fp16_supported: bool,
    explicit_sync: bool,
    /// The cm supported.
    cm_supported: Mut<bool>,

    /// The final screen shader.
    final_screen_shader: RefCell<Option<ScreenShader>>,
    pressed: RefCell<PressedHistory>,
    listeners: RefCell<Vec<ListenerHandle>>,
}

impl Object for VulkanImpl {}

#[allow(clippy::too_many_arguments)]
impl VulkanImpl {
    /// Opens the device of the backend's render node (`Context::for_drm_node`, lavapipe where the
    /// driver policy says so), the DRM formats, the pipeline cache. The error is the message
    /// the compositor's startup aborts with.
    pub fn new() -> Result<VulkanImpl, String> {
        // the render node's descriptor when there is one, else the DRM descriptor
        let drm_fd = match crate::compositor::G_COMPOSITOR.try_pin() {
            Some(c) => {
                let render = c.drm_render_node.borrow().fd;
                if render >= 0 {
                    render
                } else {
                    c.drm.borrow().fd
                }
            }
            None => -1,
        };
        let context = if drm_fd >= 0 {
            // SAFETY: the compositor keeps the descriptor open while it runs.
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(drm_fd) };
            let node = hyperwm_vulkan::DrmNode::from_fd(fd)
                .map_err(|e| format!("Couldn't open a render node: {e}"))?;
            Context::for_drm_node(node)
        } else {
            Context::new(&ContextOptions {
                application_name: "HyperWM".to_owned(),
                allow_software: true,
                ..Default::default()
            })
        }
        .map_err(|e| {
            format!(
                "Vulkan does not support this gpu ({e}), this is an issue with your gpu driver."
            )
        })?;
        VulkanImpl::with_context(context)
    }

    /// The constructor's work on a given device (tests pass a lavapipe
    /// context).
    pub fn with_context(context: Context) -> Result<VulkanImpl, String> {
        let err = |e: hyperwm_vulkan::Error| format!("Couldn't create the Vulkan renderer: {e}");
        let pool = hyperwm_vulkan::CommandPool::new(&context, context.graphics_queue().family())
            .map_err(err)?;

        use crate::render::vk::shader_layouts as l;
        let stages = vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT;
        let binding = |b: u32, ty: vk::DescriptorType, st: vk::ShaderStageFlags| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(b)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(st)
        };
        let fragment = vk::ShaderStageFlags::FRAGMENT;
        let cm_set_layout = hyperwm_vulkan::pipeline::create_descriptor_set_layout(
            &context,
            &[
                binding(
                    l::CM_UNIFORMS_BINDING,
                    vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
                    stages,
                ),
                binding(
                    l::CM_ICC_LUT_BINDING,
                    vk::DescriptorType::SAMPLED_IMAGE,
                    fragment,
                ),
                binding(
                    l::CM_ICC_SAMPLER_BINDING,
                    vk::DescriptorType::SAMPLER,
                    fragment,
                ),
            ],
        )
        .map_err(err)?;
        let draw_set_layout = hyperwm_vulkan::pipeline::create_descriptor_set_layout(
            &context,
            &[
                binding(
                    l::DRAW_PARAMS_BINDING,
                    vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
                    stages,
                ),
                binding(
                    l::DRAW_TEX0_BINDING,
                    vk::DescriptorType::SAMPLED_IMAGE,
                    fragment,
                ),
                binding(
                    l::DRAW_TEX1_BINDING,
                    vk::DescriptorType::SAMPLED_IMAGE,
                    fragment,
                ),
                binding(
                    l::DRAW_TEX2_BINDING,
                    vk::DescriptorType::SAMPLED_IMAGE,
                    fragment,
                ),
                binding(
                    l::DRAW_TEX3_BINDING,
                    vk::DescriptorType::SAMPLED_IMAGE,
                    fragment,
                ),
                binding(
                    l::DRAW_SAMPLER_BINDING,
                    vk::DescriptorType::SAMPLER,
                    fragment,
                ),
                binding(
                    l::DRAW_AUX_SAMPLER_BINDING,
                    vk::DescriptorType::SAMPLER,
                    fragment,
                ),
            ],
        )
        .map_err(err)?;
        let push = vk::PushConstantRange {
            stage_flags: stages,
            offset: 0,
            size: std::mem::size_of::<TexPush>() as u32,
        };
        let pipeline_layout = hyperwm_vulkan::pipeline::create_pipeline_layout(
            &context,
            &[cm_set_layout, draw_set_layout],
            &[push],
        )
        .map_err(err)?;

        let dummy_2d = Rc::new(
            ImageRes::new_owned(
                &context,
                1,
                1,
                1,
                vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                1,
                vk::ComponentMapping::default(),
            )
            .map_err(err)?,
        );
        let dummy_3d = Rc::new(
            ImageRes::new_owned(
                &context,
                1,
                1,
                1,
                vk::Format::R16G16B16A16_SFLOAT,
                vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                1,
                vk::ComponentMapping::default(),
            )
            .map_err(err)?,
        );
        // The 3D dummy is a 1x1x1 image, so a 3D view is needed: made apart.
        let dummy_3d = match ImageRes::new_owned(
            &context,
            1,
            1,
            2,
            vk::Format::R16G16B16A16_SFLOAT,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            1,
            vk::ComponentMapping::default(),
        ) {
            Ok(res) => Rc::new(res),
            Err(_) => dummy_3d,
        };
        hyperwm_vulkan::command::one_shot(&context, |cmd| {
            for res in [&dummy_2d, &dummy_3d] {
                res.record_use(cmd, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
                let clear = vk::ClearColorValue { float32: [0.0; 4] };
                // SAFETY: the image is in TRANSFER_DST_OPTIMAL.
                unsafe {
                    context.device().cmd_clear_color_image(
                        cmd,
                        res.raw,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &clear,
                        &[res.range()],
                    )
                };
                res.record_use(cmd, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
        })
        .map_err(err)?;

        let explicit_sync = hyperwm_vulkan::BinarySemaphore::sync_file_supported(&context);
        let mut s = VulkanImpl {
            context,
            pool,
            cm_set_layout,
            draw_set_layout,
            pipeline_layout,
            frames: RefCell::new(Vec::new()),
            rec: RefCell::new(None),
            samplers: RefCell::new(HashMap::new()),
            dummy_2d,
            dummy_3d,
            shaders_initialized: Mut::new(false),
            shaders: Mut::new(None),
            monitor_bg_fbs: RefCell::new(Vec::new()),
            bound: Mut::new(Wp::null()),
            bound_target: RefCell::new(None),
            viewport: Mut::new((0, 0, 0, 0)),
            scissor_box: Mut::new(None),
            blend: Mut::new(false),
            color_mask: Mut::new(true),
            stencil: Mut::new(StencilState::default()),
            drm_formats: Vec::new(),
            has_modifiers: false,
            fp16_supported: false,
            explicit_sync,
            cm_supported: Mut::new(true),
            final_screen_shader: RefCell::new(None),
            pressed: RefCell::new(PressedHistory {
                timers: vec![std::time::Instant::now(); POINTER_PRESSED_HISTORY_LENGTH],
                positions: vec![Vector2D::default(); POINTER_PRESSED_HISTORY_LENGTH],
                killed: 0,
                touched: 0,
            }),
            listeners: RefCell::new(Vec::new()),
        };

        let info = s.context.info();
        log!(Debug, "Creating the Vulkan renderer!");
        log!(
            Debug,
            "Using: Vulkan {}.{}",
            vk::api_version_major(info.api_version),
            vk::api_version_minor(info.api_version)
        );
        log!(Debug, "Renderer: {}", info.name);
        if !s.explicit_sync {
            log!(
                Warn,
                "Your GPU does not support explicit sync via sync_file semaphores."
            );
        }

        s.init_drm_formats();
        s.listen_for_presses();

        Ok(s)
    }

    /// The pointer press history of the screen shader (the constructor's
    /// listeners).
    fn listen_for_presses(&self) {
        let p2 = crate::event::event_bus::bus()
            .events
            .input
            .mouse
            .button
            .listen(|(e, _info)| {
                if e.state != hyperwm_protocols::wayland::WlPointerButtonState::PRESSED {
                    return;
                }
                let pos = crate::pointer::pointer_manager::mgr()
                    .pin()
                    .untransformed_position();
                let killing = crate::managers::input::input_manager::G_INPUT_MANAGER
                    .try_pin()
                    .is_some_and(|im| {
                        im.get_click_mode()
                            == crate::managers::input::input_manager::ClickBehaviorMode::Kill
                    });
                if let Some(vkimpl) = G_VULKAN.try_pin() {
                    vkimpl.add_last_press_to_history(pos, killing, false);
                }
            });
        let p3 = crate::event::event_bus::bus()
            .events
            .input
            .touch
            .down
            .listen(|(e, _info)| {
                use crate::state::monitor_state_tracker::IMonitorStateTracker;
                let bound = e.device.touch_base().bound_output.get();
                let mut pmonitor = if bound.is_empty() {
                    MonitorSp::null()
                } else {
                    crate::state::monitor_state::monitor_state()
                        .monitors()
                        .into_iter()
                        .find(|m| m.name.get() == bound)
                        .unwrap_or_default()
                };
                if !pmonitor.valid() {
                    pmonitor = crate::desktop::state::focus_state::focus_state().monitor();
                }
                if !pmonitor.valid() {
                    return;
                }
                let touch_coords = pmonitor.position.get() + e.pos * pmonitor.size.get();
                let killing = crate::managers::input::input_manager::G_INPUT_MANAGER
                    .try_pin()
                    .is_some_and(|im| {
                        im.get_click_mode()
                            == crate::managers::input::input_manager::ClickBehaviorMode::Kill
                    });
                if let Some(vkimpl) = G_VULKAN.try_pin() {
                    vkimpl.add_last_press_to_history(touch_coords, killing, true);
                }
            });
        self.listeners.borrow_mut().extend([p2, p3]);
    }

    fn add_last_press_to_history(&self, pos: Vector2D, killing: bool, touch: bool) {
        let mut h = self.pressed.borrow_mut();
        // shift the new pos and time in
        h.positions.rotate_right(1);
        h.positions[0] = pos;
        h.timers.rotate_right(1);
        h.timers[0] = std::time::Instant::now();
        // shift killed flag in
        h.killed = (h.killed << 1) | i32::from(killing);
        // shift touch flag in
        h.touched = (h.touched << 1) | i32::from(touch);
    }

    /// The shared device's context (hyperwm-embed's `Host::vulkan_device`;
    /// HyperTK takes a clone with `Context::find`).
    pub fn vulkan_context(&self) -> Option<hyperwm_vulkan::Context> {
        Some(self.context.clone())
    }

    /// The device's context.
    pub fn context(&self) -> Context {
        self.context.clone()
    }

    /// The uniform pipeline layout every renderer pipeline uses
    /// (render::vk::shader_layouts).
    pub fn pipeline_layout(&self) -> vk::PipelineLayout {
        self.pipeline_layout
    }

    // --------------------------------------------------------------------- //
    // Recording (HyperWM).

    fn new_slot(&self) -> hyperwm_vulkan::Result<FrameSlot> {
        let cmd = self.pool.allocate()?;
        // SAFETY: valid creation info.
        let fence = unsafe {
            self.context
                .device()
                .create_fence(&vk::FenceCreateInfo::default(), None)?
        };
        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
                descriptor_count: DESCRIPTOR_SETS_PER_SLOT,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: DESCRIPTOR_SETS_PER_SLOT * 3,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: DESCRIPTOR_SETS_PER_SLOT * 2,
            },
        ];
        Ok(FrameSlot {
            cmd,
            fence,
            pending: false,
            uniforms: UniformRing::new(&self.context, UNIFORM_RING_SIZE)?,
            descriptors: DescriptorPool::new(&self.context, DESCRIPTOR_SETS_PER_SLOT, &pool_sizes)?,
            keep: Vec::new(),
        })
    }

    /// Recycles every finished slot (drops what its commands used).
    fn poll_slots(&self) {
        let mut dropped: Vec<Rc<dyn Any>> = Vec::new();
        {
            let mut frames = self.frames.borrow_mut(); // leaf
            for slot in frames.iter_mut().filter(|s| s.pending) {
                // SAFETY: the fence belongs to this device.
                let done =
                    unsafe { self.context.device().get_fence_status(slot.fence) }.unwrap_or(false);
                if done {
                    slot.pending = false;
                    dropped.append(&mut slot.keep);
                }
            }
        }
        drop(dropped);
    }

    /// Waits for slot `i` and recycles it.
    fn wait_slot(&self, i: usize) {
        let fence = {
            let frames = self.frames.borrow(); // leaf
            if !frames[i].pending {
                return;
            }
            frames[i].fence
        };
        // SAFETY: the fence belongs to this device and was submitted.
        if let Err(e) = unsafe {
            self.context
                .device()
                .wait_for_fences(&[fence], true, u64::MAX)
        } {
            rassert!(
                e != vk::Result::ERROR_DEVICE_LOST,
                "Aborting, the Vulkan device was lost. Cannot continue until proper GPU reset handling is implemented."
            );
            log!(Err, "vkWaitForFences failed: {:?}", e);
        }
        let dropped = {
            let mut frames = self.frames.borrow_mut(); // leaf
            frames[i].pending = false;
            std::mem::take(&mut frames[i].keep)
        };
        drop(dropped);
    }

    /// Begins a recording when none is in progress; returns its command
    /// buffer.
    fn ensure_recording(&self) -> Option<vk::CommandBuffer> {
        if let Some(rec) = self.rec.borrow().as_ref() {
            return Some(self.frames.borrow()[rec.slot].cmd);
        }
        self.poll_slots();
        let free = self.frames.borrow().iter().position(|s| !s.pending);
        let slot = match free {
            Some(i) => i,
            None => {
                let count = self.frames.borrow().len();
                if count < FRAME_SLOTS_MAX {
                    match self.new_slot() {
                        Ok(s) => {
                            self.frames.borrow_mut().push(s);
                            count
                        }
                        Err(e) => {
                            log!(Err, "Vulkan: cannot create a frame slot: {}", e);
                            return None;
                        }
                    }
                } else {
                    // the oldest submitted slot
                    self.wait_slot(0);
                    0
                }
            }
        };
        let cmd = {
            let mut frames = self.frames.borrow_mut(); // leaf
            let s = &mut frames[slot];
            s.uniforms.reset();
            if let Err(e) = s.descriptors.reset() {
                log!(Err, "Vulkan: descriptor pool reset failed: {}", e);
            }
            // SAFETY: the fence is unsignalled or signalled and unused (its
            // slot is not pending).
            let _ = unsafe { self.context.device().reset_fences(&[s.fence]) };
            s.cmd
        };
        let begin = vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
        // SAFETY: the command buffer is not pending (its slot finished).
        if let Err(e) = unsafe { self.context.device().begin_command_buffer(cmd, &begin) } {
            log!(Err, "Vulkan: vkBeginCommandBuffer failed: {:?}", e);
            return None;
        }
        *self.rec.borrow_mut() = Some(Recording {
            slot,
            pass: None,
            acquired: Vec::new(),
            waits: Vec::new(),
        });
        Some(cmd)
    }

    fn current_cmd(&self) -> Option<vk::CommandBuffer> {
        let rec = self.rec.borrow();
        let rec = rec.as_ref()?;
        Some(self.frames.borrow()[rec.slot].cmd)
    }

    /// Ends the active render pass instance, if any.
    fn end_pass(&self) {
        let Some(cmd) = self.current_cmd() else {
            return;
        };
        let had = self.rec.borrow_mut().as_mut().and_then(|r| r.pass.take());
        if had.is_some() {
            hyperwm_vulkan::barrier::end_rendering(&self.context, cmd);
        }
    }

    /// Keeps `value` until the current recording's commands finished (or
    /// drops it at once when nothing is recording or pending).
    pub fn keep_alive(&self, value: Rc<dyn Any>) {
        let slot = self.rec.borrow().as_ref().map(|r| r.slot);
        match slot {
            Some(i) => self.frames.borrow_mut()[i].keep.push(value),
            None => drop(value),
        }
    }

    /// Runs `f` with the recording's command buffer outside a render pass
    /// instance (uploads, barriers, copies): GL's ordering of uploads and
    /// state changes against draws.
    pub fn record_outside_rendering(&self, f: &mut dyn FnMut(vk::CommandBuffer)) {
        let Some(cmd) = self.ensure_recording() else {
            return;
        };
        self.end_pass();
        f(cmd);
        // Uploads outside frames (surfaces committing while nothing is
        // drawn) are submitted once enough piled up, as GL drivers flush on
        // their own.
        let pile = self
            .rec
            .borrow()
            .as_ref()
            .map_or(0, |r| self.frames.borrow()[r.slot].keep.len());
        if pile >= RECORDING_KEEP_LIMIT {
            self.flush(None, None);
        }
    }

    /// Submits the recording (`glFlush`): ends the pass, gives acquired
    /// dmabufs back, waits for the external images' timelines and signals
    /// `signal`. `keep` stays alive with the submission. False when the
    /// submission failed or nothing was recorded and nothing is signalled.
    pub(crate) fn flush(&self, signal: Option<vk::Semaphore>, keep: Option<Rc<dyn Any>>) -> bool {
        if signal.is_some() && self.rec.borrow().is_none() {
            // An empty submission still signals.
            if self.ensure_recording().is_none() {
                return false;
            }
        }
        let Some(cmd) = self.current_cmd() else {
            return false;
        };
        self.end_pass();
        let rec = self.rec.borrow_mut().take().expect("a recording");
        for res in &rec.acquired {
            res.record_release(cmd);
        }
        let device = self.context.device();
        // SAFETY: the command buffer is recording outside a render pass.
        if let Err(e) = unsafe { device.end_command_buffer(cmd) } {
            log!(Err, "Vulkan: vkEndCommandBuffer failed: {:?}", e);
            return false;
        }
        let waits: Vec<vk::SemaphoreSubmitInfo<'_>> = rec
            .waits
            .iter()
            .map(|&(semaphore, value)| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(semaphore)
                    .value(value)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let signals: Vec<vk::SemaphoreSubmitInfo<'_>> = signal
            .iter()
            .map(|&s| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(s)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(cmd)];
        let submit = vk::SubmitInfo2::default()
            .wait_semaphore_infos(&waits)
            .command_buffer_infos(&buffers)
            .signal_semaphore_infos(&signals);
        let fence = self.frames.borrow()[rec.slot].fence;
        let result = self.context.graphics_queue().submit(&[submit], fence);
        {
            let mut frames = self.frames.borrow_mut(); // leaf
            let slot = &mut frames[rec.slot];
            slot.keep
                .extend(rec.acquired.iter().map(|r| r.clone() as Rc<dyn Any>));
            if let Some(k) = keep {
                slot.keep.push(k);
            }
            slot.pending = result.is_ok();
        }
        if let Err(e) = result {
            if matches!(e, hyperwm_vulkan::Error::Vk(vk::Result::ERROR_DEVICE_LOST)) {
                rassert!(
                    false,
                    "Aborting, the Vulkan device was lost. Cannot continue until proper GPU reset handling is implemented."
                );
            }
            log!(Err, "Vulkan: queue submission failed: {}", e);
            // The slot's resources go now: nothing runs.
            let dropped = std::mem::take(&mut self.frames.borrow_mut()[rec.slot].keep);
            drop(dropped);
            return false;
        }
        true
    }

    /// Submits the recording and waits for every submission (`glFinish`).
    pub fn finish(&self) {
        self.flush(None, None);
        let count = self.frames.borrow().len();
        for i in 0..count {
            self.wait_slot(i);
        }
    }

    /// Submits the recording with an exportable semaphore and returns its
    /// sync_file, signalled when every command so far finished (the native
    /// fence of an EGL sync created after `glFlush`).
    pub fn create_sync_file(&self) -> Option<OwnedFd> {
        if !self.explicit_sync {
            return None;
        }
        let semaphore = match hyperwm_vulkan::BinarySemaphore::new(&self.context, true) {
            Ok(s) => Rc::new(s),
            Err(e) => {
                log!(Err, "Vulkan: exportable semaphore failed: {}", e);
                return None;
            }
        };
        if !self.flush(Some(semaphore.raw), Some(semaphore.clone())) {
            return None;
        }
        match semaphore.export_sync_file() {
            Ok(fd) => Some(fd),
            Err(e) => {
                log!(Err, "Vulkan: sync_file export failed: {}", e);
                None
            }
        }
    }

    /// The sampler of `desc` (cached).
    fn sampler(&self, desc: &SamplerDesc) -> vk::Sampler {
        if let Some(&s) = self.samplers.borrow().get(desc) {
            return s;
        }
        let s = hyperwm_vulkan::pipeline::create_sampler(&self.context, desc).unwrap_or_else(|e| {
            log!(Err, "Vulkan: sampler failed: {}", e);
            vk::Sampler::null()
        });
        self.samplers.borrow_mut().insert(*desc, s);
        s
    }

    /// The target draws go into: the bound framebuffer's attachments.
    pub(crate) fn current_target(&self) -> Option<RenderTarget> {
        if let Some(fb) = self.bound.get().try_pin() {
            return fb.render_target();
        }
        self.bound_target.borrow().clone()
    }

    /// Makes the current target's render pass instance active (begins it
    /// when another or none is).
    fn ensure_pass(&self) -> Option<RenderTarget> {
        let target = self.current_target()?;
        let cmd = self.ensure_recording()?;
        let active_same = self
            .rec
            .borrow()
            .as_ref()
            .and_then(|r| r.pass.as_ref().map(|p| p.same(&target)))
            .unwrap_or(false);
        if active_same {
            return Some(target);
        }
        self.end_pass();
        let mut acquired = Vec::new();
        for c in &target.colors {
            if c.record_use(cmd, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL) {
                acquired.push(c.clone());
            }
            self.keep_alive(c.clone());
        }
        if let Some(s) = &target.stencil {
            s.record_use(cmd, vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL);
            self.keep_alive(s.clone());
        }
        let colors: Vec<hyperwm_vulkan::barrier::RenderingAttachment> = target
            .colors
            .iter()
            .map(|c| hyperwm_vulkan::barrier::RenderingAttachment {
                view: c.attach_view,
                layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                load: hyperwm_vulkan::barrier::AttachmentLoad::Load,
                store: true,
            })
            .collect();
        let ds = target
            .stencil
            .as_ref()
            .map(|s| hyperwm_vulkan::barrier::RenderingAttachment {
                view: s.attach_view,
                layout: vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                load: hyperwm_vulkan::barrier::AttachmentLoad::Load,
                store: true,
            });
        let area = vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent: target.extent(),
        };
        hyperwm_vulkan::barrier::begin_rendering(&self.context, cmd, area, &colors, ds.as_ref());
        if let Some(rec) = self.rec.borrow_mut().as_mut() {
            rec.pass = Some(target.clone());
            rec.acquired.extend(acquired);
        }
        Some(target)
    }

    /// Makes `res` sampleable in the recording; false when it is an
    /// attachment of the current target (a feedback loop GL leaves
    /// undefined), then the draw binds the dummy instead.
    fn prepare_sampled(&self, res: &Rc<ImageRes>, target: Option<&RenderTarget>) -> bool {
        if target.is_some_and(|t| t.contains(res)) {
            log!(
                Err,
                "Vulkan: a draw samples an attachment of its own target"
            );
            return false;
        }
        let Some(cmd) = self.ensure_recording() else {
            return false;
        };
        if !res.ready_for(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL) {
            self.end_pass();
            if res.record_use(cmd, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                && let Some(rec) = self.rec.borrow_mut().as_mut()
            {
                rec.acquired.push(res.clone());
            }
        }
        if let Some((semaphore, value)) = res.external_wait()
            && let Some(rec) = self.rec.borrow_mut().as_mut()
            && !rec.waits.iter().any(|&(s, v)| s == semaphore && v >= value)
        {
            rec.waits.push((semaphore, value));
        }
        self.keep_alive(res.clone());
        true
    }

    /// Records a draw's pipeline, descriptors and push constants into the
    /// current target's pass (the shader and its uniforms).
    pub(crate) fn prepare_draw(&self, input: &DrawInput<'_>) -> Option<PreparedDraw> {
        for attempt in 0..2 {
            match self.try_prepare_draw(input) {
                Ok(p) => return Some(p),
                Err(true) if attempt == 0 => {
                    // The slot's uniforms or descriptors are used up: submit
                    // and continue in a fresh one.
                    self.flush(None, None);
                }
                Err(_) => return None,
            }
        }
        None
    }

    /// Err(true): out of uniform or descriptor space; Err(false): failure.
    fn try_prepare_draw(&self, input: &DrawInput<'_>) -> Result<PreparedDraw, bool> {
        let target = self.current_target();
        let Some(target_now) = target.as_ref() else {
            log!(Err, "Vulkan: a draw without a bound framebuffer");
            return Err(false);
        };
        // Textures first: their barriers end the pass.
        let mut views = [self.dummy_2d.sample_view; 4];
        let mut layouts = [vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL; 4];
        let mut levels = 1;
        for (i, tex) in input.textures.iter().enumerate() {
            if let Some(res) = tex
                && res.depth == 1
                && self.prepare_sampled(res, Some(target_now))
            {
                views[i] = res.sample_view;
                layouts[i] = if res.is_external() {
                    res.layout.get()
                } else {
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
                };
                if i == 0 {
                    levels = res.levels;
                }
            }
        }
        let mut lut_view = self.dummy_3d.sample_view;
        if let Some((_, Some(lut))) = &input.cm
            && lut.depth > 1
            && self.prepare_sampled(lut, Some(target_now))
        {
            lut_view = lut.sample_view;
        }

        let target = self.ensure_pass().ok_or(false)?;
        let cmd = self.current_cmd().ok_or(false)?;
        let prepared_shaders = self.shaders.get().ok_or(false)?;

        // The pipeline.
        let (colors, count) = target.color_formats();
        let blend = input.blend.unwrap_or(self.blend.get());
        let key = PipelineKey {
            vertex: input.vertex,
            colors,
            color_count: count,
            write_second: input.mirror && count > 1,
            ds: target.ds_format(),
            blend,
            color_write: self.color_mask.get(),
        };
        let vertex_module = match input.vertex {
            VertexKind::Quad => prepared_shaders.tex_vert,
            VertexKind::Mesh => prepared_shaders.tex_mesh_vert,
        };
        let pipeline = input
            .shader
            .pipeline(&key, vertex_module, self.pipeline_layout)
            .ok_or(false)?;

        // Uniforms and descriptors.
        let cm_bytes = input
            .cm
            .as_ref()
            .map(|(u, _)| u.as_bytes())
            .unwrap_or([0u8; hyperwm_vulkan::cm::CmUniforms::SIZE]);
        let params_range = (input.params.len() as u64)
            .max(MIN_UNIFORM_RANGE)
            .div_ceil(16)
            * 16;
        let main_sampler = self.sampler(&input.sampler.desc(levels));
        let aux_sampler = self.sampler(&SamplerDesc::default());
        let (cm_offset, params_offset, cm_set, draw_set, ubo) = {
            let mut frames = self.frames.borrow_mut(); // leaf
            let slot_index = self.rec.borrow().as_ref().map(|r| r.slot).ok_or(false)?;
            let slot = &mut frames[slot_index];
            let cm_offset = slot
                .uniforms
                .push(&cm_bytes, cm_bytes.len() as u64)
                .ok_or(true)?;
            let params_offset = slot.uniforms.push(input.params, params_range).ok_or(true)?;
            let cm_set = slot.descriptors.allocate(self.cm_set_layout).ok_or(true)?;
            let draw_set = slot
                .descriptors
                .allocate(self.draw_set_layout)
                .ok_or(true)?;
            (
                cm_offset,
                params_offset,
                cm_set,
                draw_set,
                slot.uniforms.buffer(),
            )
        };

        use crate::render::vk::shader_layouts as l;
        let cm_buffer = [vk::DescriptorBufferInfo {
            buffer: ubo,
            offset: 0,
            range: cm_bytes.len() as u64,
        }];
        let params_buffer = [vk::DescriptorBufferInfo {
            buffer: ubo,
            offset: 0,
            range: params_range,
        }];
        let lut_image = [vk::DescriptorImageInfo {
            sampler: vk::Sampler::null(),
            image_view: lut_view,
            image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        }];
        let aux_info = [vk::DescriptorImageInfo {
            sampler: aux_sampler,
            image_view: vk::ImageView::null(),
            image_layout: vk::ImageLayout::UNDEFINED,
        }];
        let main_info = [vk::DescriptorImageInfo {
            sampler: main_sampler,
            image_view: vk::ImageView::null(),
            image_layout: vk::ImageLayout::UNDEFINED,
        }];
        let tex_infos: Vec<[vk::DescriptorImageInfo; 1]> = (0..4)
            .map(|i| {
                [vk::DescriptorImageInfo {
                    sampler: vk::Sampler::null(),
                    image_view: views[i],
                    image_layout: layouts[i],
                }]
            })
            .collect();
        let mut writes = vec![
            vk::WriteDescriptorSet::default()
                .dst_set(cm_set)
                .dst_binding(l::CM_UNIFORMS_BINDING)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                .buffer_info(&cm_buffer),
            vk::WriteDescriptorSet::default()
                .dst_set(cm_set)
                .dst_binding(l::CM_ICC_LUT_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&lut_image),
            vk::WriteDescriptorSet::default()
                .dst_set(cm_set)
                .dst_binding(l::CM_ICC_SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&aux_info),
            vk::WriteDescriptorSet::default()
                .dst_set(draw_set)
                .dst_binding(l::DRAW_PARAMS_BINDING)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                .buffer_info(&params_buffer),
            vk::WriteDescriptorSet::default()
                .dst_set(draw_set)
                .dst_binding(l::DRAW_SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&main_info),
            vk::WriteDescriptorSet::default()
                .dst_set(draw_set)
                .dst_binding(l::DRAW_AUX_SAMPLER_BINDING)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&aux_info),
        ];
        let tex_bindings = [
            l::DRAW_TEX0_BINDING,
            l::DRAW_TEX1_BINDING,
            l::DRAW_TEX2_BINDING,
            l::DRAW_TEX3_BINDING,
        ];
        for (i, info) in tex_infos.iter().enumerate() {
            writes.push(
                vk::WriteDescriptorSet::default()
                    .dst_set(draw_set)
                    .dst_binding(tex_bindings[i])
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(info),
            );
        }
        let device = self.context.device();
        // SAFETY: the sets were allocated from this frame's pool and are
        // not in use; every view and sampler is alive.
        unsafe { device.update_descriptor_sets(&writes, &[]) };

        // Vertices of a mesh.
        let mut vertex_count = 4;
        if let VertexKind::Mesh = input.vertex {
            let vertices = input.mesh.unwrap_or(&[]);
            let mut bytes = Vec::with_capacity(vertices.len() * 16);
            for v in vertices {
                for f in [v.x, v.y, v.u, v.v] {
                    bytes.extend_from_slice(&f.to_ne_bytes());
                }
            }
            if bytes.is_empty() {
                return Err(false);
            }
            let buffer = hyperwm_vulkan::Buffer::new(
                &self.context,
                bytes.len() as u64,
                vk::BufferUsageFlags::VERTEX_BUFFER,
                true,
            )
            .map_err(|e| {
                log!(Err, "Vulkan: mesh buffer failed: {}", e);
                false
            })?;
            buffer.write(0, &bytes);
            // SAFETY: a vertex buffer of this device, bound inside the pass.
            unsafe { device.cmd_bind_vertex_buffers(cmd, 0, &[buffer.raw], &[0]) };
            self.keep_alive(Rc::new(buffer));
            vertex_count = vertices.len() as u32;
        }

        // SAFETY: the pipeline, layout and sets belong to this device; the
        // dynamic offsets are those of the ring blocks written above.
        unsafe {
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline_layout,
                0,
                &[cm_set, draw_set],
                &[cm_offset, params_offset],
            );
            device.cmd_push_constants(
                cmd,
                self.pipeline_layout,
                vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                0,
                input.push.as_bytes(),
            );
        }
        if key.ds != vk::Format::UNDEFINED {
            hyperwm_vulkan::pipeline::record_stencil_state(&self.context, cmd, &self.stencil.get());
        }
        self.keep_alive(input.shader.clone());
        Ok(PreparedDraw { vertex_count })
    }

    /// Of a prepared draw with the current viewport and scissor.
    pub(crate) fn draw_arrays(&self, prepared: &PreparedDraw) {
        let Some(target) = self.ensure_pass() else {
            return;
        };
        let Some(cmd) = self.current_cmd() else {
            return;
        };
        let extent = target.extent();
        let Some(scissor) = self.current_scissor(extent) else {
            return;
        };
        let (x, y, w, h) = self.viewport.get();
        let (w, h) = if w <= 0 || h <= 0 {
            (extent.width as i32, extent.height as i32)
        } else {
            (w, h)
        };
        hyperwm_vulkan::barrier::set_viewport(
            &self.context,
            cmd,
            x as f32,
            y as f32,
            w as f32,
            h as f32,
        );
        hyperwm_vulkan::barrier::set_scissor(&self.context, cmd, scissor);
        // SAFETY: a pipeline is bound inside the active pass (prepare_draw).
        unsafe {
            self.context
                .device()
                .cmd_draw(cmd, prepared.vertex_count, 1, 0, 0)
        };
    }

    /// The scissor of a draw: the scissor box clipped to the target, the
    /// whole target without one; `None` when nothing remains.
    fn current_scissor(&self, extent: vk::Extent2D) -> Option<vk::Rect2D> {
        match self.scissor_box.get() {
            Some(b) => hyperwm_vulkan::barrier::clip_rect(
                b.x.round() as i64,
                b.y.round() as i64,
                b.w.round() as i64,
                b.h.round() as i64,
                extent,
            ),
            None => Some(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent,
            }),
        }
    }

    /// Under the current scissor.
    pub fn clear_color_attachment(&self, attachment: u32, value: vk::ClearColorValue) {
        let Some(target) = self.ensure_pass() else {
            return;
        };
        if attachment as usize >= target.colors.len() {
            return;
        }
        let Some(cmd) = self.current_cmd() else {
            return;
        };
        if let Some(rect) = self.current_scissor(target.extent()) {
            hyperwm_vulkan::barrier::clear_color_rects(
                &self.context,
                cmd,
                attachment,
                value,
                &[rect],
            );
        }
    }

    /// Every colour attachment of the bound framebuffer under the current scissor.
    pub fn clear_all_color(&self, rgba: &[f32; 4]) {
        let Some(target) = self.ensure_pass() else {
            return;
        };
        for i in 0..target.colors.len() as u32 {
            self.clear_color_attachment(i, vk::ClearColorValue { float32: *rgba });
        }
    }

    /// Under the current scissor.
    pub fn clear_stencil(&self, value: u32) {
        let Some(target) = self.ensure_pass() else {
            return;
        };
        if target.stencil.is_none() {
            return;
        }
        let Some(cmd) = self.current_cmd() else {
            return;
        };
        if let Some(rect) = self.current_scissor(target.extent()) {
            hyperwm_vulkan::barrier::clear_stencil_rects(&self.context, cmd, value, &[rect]);
        }
    }

    /// Binds a framebuffer object for the next draws.
    pub(crate) fn bind_framebuffer_obj(&self, fb: Wp<VkFramebuffer>) {
        self.bound.set(fb);
        *self.bound_target.borrow_mut() = None;
    }

    /// Binds a target by value (an output buffer, a test target).
    pub fn bind_target(&self, target: Option<RenderTarget>) {
        self.bound.set(Wp::null());
        *self.bound_target.borrow_mut() = target;
    }

    pub fn unbind_framebuffer(&self) {
        self.bound.set(Wp::null());
        *self.bound_target.borrow_mut() = None;
    }

    /// A pass on the deleted target ends, a binding of it goes.
    pub(crate) fn on_framebuffer_deleted(&self, target: &RenderTarget) {
        let active = self
            .rec
            .borrow()
            .as_ref()
            .and_then(|r| r.pass.as_ref().map(|p| p.same(target)))
            .unwrap_or(false);
        if active {
            self.end_pass();
        }
        if self
            .bound_target
            .borrow()
            .as_ref()
            .is_some_and(|t| t.same(target))
        {
            *self.bound_target.borrow_mut() = None;
        }
    }

    /// The colour and/or depth-stencil contents become undefined (their next use transitions from
    /// UNDEFINED).
    pub(crate) fn invalidate_target(
        &self,
        target: &RenderTarget,
        color: bool,
        depth_stencil: bool,
    ) {
        let active = self
            .rec
            .borrow()
            .as_ref()
            .and_then(|r| r.pass.as_ref().map(|p| p.same(target)))
            .unwrap_or(false);
        if active {
            self.end_pass();
        }
        let undefine = |res: &Rc<ImageRes>| {
            if !res.is_foreign() && !res.is_external() {
                res.layout.set(vk::ImageLayout::UNDEFINED);
            }
        };
        if color {
            target.colors.iter().for_each(undefine);
        }
        if depth_stencil && let Some(s) = &target.stencil {
            undefine(s);
        }
    }

    /// Reads `width` x `height` at (`x`, `y`) of `res` into `out` as
    /// `format` rows of `stride` bytes (`glReadPixels`): submits and waits
    /// for every recorded command first.
    pub(crate) fn read_back(
        &self,
        res: &Rc<ImageRes>,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        format: &hyperwm_vulkan::format::FormatInfo,
        stride: usize,
        out: &mut [u8],
    ) -> bool {
        if !res.is_foreign() && !res.is_external() && res.layout.get() == vk::ImageLayout::UNDEFINED
        {
            // Never drawn (or invalidated): GL reads undefined contents; so
            // do we, from a defined layout.
            self.record_outside_rendering(&mut |cmd| {
                res.record_use(cmd, vk::ImageLayout::TRANSFER_SRC_OPTIMAL);
            });
        }
        self.finish();
        let source = if res.is_foreign() {
            hyperwm_vulkan::transfer::ReadSource::Foreign
        } else {
            hyperwm_vulkan::transfer::ReadSource::Local(res.layout.get())
        };
        let rect = hyperwm_vulkan::transfer::TexelRect {
            x,
            y,
            width,
            height,
        };
        if let Err(e) = hyperwm_vulkan::transfer::read_region(
            &self.context,
            res.raw,
            res.format,
            source,
            rect,
            format.vk,
            stride,
            out,
        ) {
            log!(Err, "Vulkan: read-back failed: {}", e);
            return false;
        }
        if format.swaps_channels() {
            swap_red_blue(
                out,
                format.bytes_per_pixel as usize,
                width as usize,
                height as usize,
                stride,
            );
        }
        true
    }

    /// Reads `width` x `height` at (`x`, `y`) of a texture's image into
    /// `out` as `fourcc` rows of `stride` bytes (the read-back of
    /// screencopy and tests; HyperWM). False without an image or format.
    pub fn read_texture_pixels(
        &self,
        texture: &Sp<dyn ITexture>,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
        fourcc: u32,
        stride: usize,
        out: &mut [u8],
    ) -> bool {
        let Some(res) = texture_res(texture) else {
            return false;
        };
        let Some(format) = hyperwm_vulkan::format::format_info(fourcc) else {
            return false;
        };
        self.read_back(&res, x, y, width, height, &format, stride, out)
    }

    /// Sets the stencil state of the next draws (`glEnable(GL_STENCIL_TEST)`,
    /// `glStencilFunc`, `glStencilOp`, `glStencilMask`).
    pub fn set_stencil_state(&self, state: StencilState) {
        self.stencil.set(state);
    }

    /// The stencil state of the next draws (added by unit blur, which turns
    /// only the stencil test off).
    pub fn stencil_state(&self) -> StencilState {
        self.stencil.get()
    }

    /// The cm supported.
    pub fn cm_supported(&self) -> bool {
        self.cm_supported.get()
    }

    /// On every channel.
    pub fn set_color_mask(&self, enabled: bool) {
        self.color_mask.set(enabled);
    }

    // --------------------------------------------------------------------- //
    // The renderer interface, in the order of the trait.

    fn get_mods_for_format(&self, format: u32) -> Option<Vec<u64>> {
        if !self.context.extensions().dmabuf {
            return None;
        }
        Some(
            self.context
                .format_modifiers(format, vk::ImageUsageFlags::SAMPLED)
                .iter()
                .map(|m| m.modifier)
                .collect(),
        )
    }

    fn init_drm_formats(&mut self) {
        let disable_mods = crate::helpers::env::env::env_enabled("HYPERWM_RENDER_NO_MODIFIERS");
        if disable_mods {
            log!(Warn, "HYPERWM_RENDER_NO_MODIFIERS set, disabling modifiers");
        }

        if !self.context.extensions().dmabuf {
            log!(Err, "Vulkan: No dmabuf import, DMABufs will not work.");
            return;
        }

        log!(Debug, "Supported DMA-BUF formats:");

        let mut dma_formats = Vec::new();
        for info in hyperwm_vulkan::format::formats() {
            let fmt = info.drm;
            let Some(mods) = advertised_modifiers(self.get_mods_for_format(fmt), disable_mods)
            else {
                continue;
            };

            self.has_modifiers = self.has_modifiers || !mods.is_empty();
            log!(Debug, "Vulkan: GPU Supports Format {:#x}", fmt);
            for m in &mods {
                log!(Debug, "Vulkan: | with modifier {:#x}", m);
            }

            dma_formats.push(DrmFormat {
                drm_format: fmt,
                modifiers: mods,
            });
        }

        log!(
            Debug,
            "Vulkan: {} formats found in total.",
            dma_formats.len()
        );

        if dma_formats.is_empty() {
            log!(
                Warn,
                "Vulkan: WARNING: No dmabuf formats were found, dmabuf will be disabled. This will degrade performance, but is most likely a driver issue or a very old GPU."
            );
        }

        self.drm_formats = dma_formats;

        // FP16 needs both a half float renderable color buffer and the drm format
        self.fp16_supported = hyperwm_vulkan::format::supports_render_target(
            &self.context,
            vk::Format::R16G16B16A16_SFLOAT,
        ) && self
            .drm_formats
            .iter()
            .any(|f| f.drm_format == hyperwm_drm::DRM_FORMAT_ABGR16161616F);

        if !self.fp16_supported {
            log!(
                Warn,
                "Your GPU does not support rendering to FP16 buffers, some effects and CM settings might be unavailable."
            );
        }
    }

    pub fn begin_simple(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &Region,
        rb: Sp<dyn IRenderbuffer>,
        fb: Sp<dyn IFramebuffer>,
    ) {
        ctx.data.borrow_mut().monitor = monitor.downgrade();

        let fbo = if rb.valid() { rb.get_fb() } else { fb };

        let size = fbo.framebuffer_base().size.get();
        self.set_viewport(0, 0, size.x as i32, size.y as i32);

        if !self.shaders_initialized.get() {
            self.init_shaders("");
        }

        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.transform_damage = false;
            data.damage = damage.clone();
            data.final_damage = damage.clone();
        }

        ctx.vk.borrow_mut().fake_frame = true;

        G_RENDERER.pin().bind_fb(ctx, fbo.clone());
        ctx.vk.borrow_mut().offloaded_framebuffer = false;

        let mut data = ctx.data.borrow_mut(); // leaf
        data.main_fb = data.current_fb.clone();
        data.out_fb = fbo;
    }

    pub fn begin(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        damage: &Region,
        fb: Sp<dyn IFramebuffer>,
        final_damage: Option<Region>,
    ) -> bool {
        ctx.data.borrow_mut().monitor = monitor.downgrade();

        let ts = monitor.transformed_size.get();
        self.set_viewport(0, 0, ts.x as i32, ts.y as i32);

        if !self.shaders_initialized.get() {
            self.init_shaders("");
        }

        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.transform_damage = false;
            data.damage = damage.clone();
            data.final_damage = final_damage.unwrap_or_else(|| damage.clone());
        }

        ctx.vk.borrow_mut().fake_frame = fb.valid();

        let renderer = G_RENDERER.pin();
        if !ctx.read_only_effects() && renderer.reload_screen_shader.get() {
            renderer.reload_screen_shader.set(false);
            let pshader = ConfigValue::<String>::new("decoration:screen_shader");
            self.apply_screen_shader(&pshader.get());
        }

        let work_buffer = renderer.get_work_buffer(ctx, None);
        if !work_buffer.valid() {
            return false;
        }
        renderer.bind_fb(ctx, work_buffer);
        ctx.vk.borrow_mut().offloaded_framebuffer = true;
        if !ctx.data.borrow().damage.empty()
            && let Some(cur) = vk_framebuffer_of(&ctx.data.borrow().current_fb)
        {
            cur.clear_after_invalidation();
        }

        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.main_fb = data.current_fb.clone();
            data.out_fb = if fb.valid() {
                fb
            } else {
                ctx.current_renderbuffer.get().get_fb()
            };
        }

        let main_fb = ctx.data.borrow().main_fb.clone();
        let fake_frame = ctx.vk.borrow().fake_frame;
        if ctx.read_only_effects() {
            // Borrowed scratch must not write through an output's MRT attachment.
            main_fb.disable_mirror();
        } else if monitor.needs_unmodified_copy() && !fake_frame {
            let resources = monitor.resources().pin();
            if !resources.mirror_tex.get().valid() {
                resources.enable_mirror();
            }
            main_fb.enable_mirror(resources.mirror_tex.get());
        } else {
            let resources = monitor.resources().pin();
            if resources.mirror_tex.get().valid() {
                resources.disable_mirror();
            }
            main_fb.disable_mirror();
        }
        true
    }

    /// The final colour management, the screen shader and the blit to the output, the mirror copy.
    pub fn end(&self, ctx: &RenderContext) {
        let pzoomdisableaa = config_int("cursor:zoom_disable_aa");
        let pmonitor = ctx.data.borrow().monitor.lock();

        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.current_window = Wp::null();
            data.surface = Wp::null();
            data.clip_box = CBox::default();
        }

        let renderer = G_RENDERER.pin();
        // end the render, copy the data to the main framebuffer
        if ctx.vk.borrow().offloaded_framebuffer {
            let final_damage = ctx.data.borrow().final_damage.clone();
            ctx.data.borrow_mut().damage = final_damage;
            if ctx.mode.get() != RenderMode::Normal {
                let (out_fb, current_fb) = {
                    let data = ctx.data.borrow();
                    (data.out_fb.clone(), data.current_fb.clone())
                };
                let target_size = out_fb.framebuffer_base().size.get();
                let texture = current_fb.get_texture();

                // nothing copies this frame for screen sharing: the cursor goes in as it is
                renderer.draw_deferred_elements(ctx);

                renderer.bind_fb(ctx, out_fb);
                ctx.data.borrow_mut().fb_size = target_size;
                renderer.set_projection_type(ctx, RenderProjectionType::Export);
                {
                    let mut data = ctx.data.borrow_mut(); // leaf
                    data.transform_damage = false;
                    data.damage = Region::from_rect(0.0, 0.0, target_size.x, target_size.y);
                }
                self.set_viewport(0, 0, target_size.x as i32, target_size.y as i32);

                self.blend(false);
                self.render_texture_primitive(
                    ctx,
                    texture,
                    &CBox::from_pos_size(Vector2D::default(), target_size),
                );
                self.blend(true);
            } else {
                let ts = pmonitor.transformed_size.get();
                let mut monbox = CBox::new(0.0, 0.0, ts.x, ts.y);

                let (zoom, use_mouse) = {
                    let data = ctx.data.borrow();
                    (data.mouse_zoom_factor, data.mouse_zoom_use_mouse)
                };
                if zoom == 1.0 {
                    pmonitor.zoom_controller.reset_camera_state.set(true);
                }
                pmonitor.zoom_controller.apply_zoom_transform(
                    &pmonitor,
                    zoom,
                    use_mouse,
                    &mut monbox,
                );

                if zoom != 1.0 && use_mouse && pzoomdisableaa != 0 {
                    ctx.data.borrow_mut().use_nearest_neighbor = true;
                }

                // copy the damaged areas into the mirror buffer
                // we can't use the offloadFB for mirroring / ss, as it contains artifacts from blurring
                if pmonitor.needs_a_copy_fb() && !ctx.vk.borrow().fake_frame {
                    let resources = pmonitor.resources().pin();
                    if self.save_buffer_for_mirror(ctx, &monbox) {
                        resources.mark_mirror_fb_updated();
                    } else {
                        resources.invalidate_mirror_fb();
                    }
                }

                // The software cursor comes after the mirror copy: a capture without the
                // cursor and the mirrored outputs read the copy, which holds none (the
                // capture draws the cursor itself when it is asked to, a mirrored output
                // draws its own). The zoom's nearest-neighbour sampling is for the picture,
                // not for the cursor.
                let nearest =
                    std::mem::replace(&mut ctx.data.borrow_mut().use_nearest_neighbor, false);
                renderer.draw_deferred_elements(ctx);
                ctx.data.borrow_mut().use_nearest_neighbor = nearest;

                self.blend(false);

                let main_fb = ctx.data.borrow().main_fb.clone();
                let needs_cm = !same_description(
                    &pmonitor.image_description.get(),
                    &main_fb.image_description(),
                );
                let block_screen_shader = ctx.data.borrow().block_screen_shader;
                let wants_final_shader = !block_screen_shader
                    && (self.final_screen_shader.borrow().is_some()
                        || renderer.crashing_in_progress.get());

                let mut final_texture = ctx.data.borrow().current_fb.get_texture();
                let mut final_box = monbox;
                let mut post_process_fbs: Vec<Sp<dyn IFramebuffer>> = Vec::new();
                let mut saved_descriptions: Vec<PImageDescription> = Vec::new();
                let mut final_cm_complete = false;

                if wants_final_shader {
                    if needs_cm {
                        let pp = renderer.get_work_buffer(ctx, None);
                        if pp.valid() {
                            saved_descriptions.push(pp.image_description());
                            pp.set_image_description(pmonitor.image_description.get());

                            {
                                let _guard = renderer.bind_temp_fb(ctx, pp.clone());
                                if let Some(vfb) = vk_framebuffer_of(&pp) {
                                    vfb.clear_after_invalidation();
                                }
                                renderer.set_projection_type(ctx, RenderProjectionType::Monitor);
                                ctx.data.borrow_mut().transform_damage = false;
                                self.render_texture(
                                    ctx,
                                    final_texture.clone(),
                                    &final_box,
                                    TextureRenderData {
                                        final_monitor_cm: true,
                                        ..Default::default()
                                    },
                                );
                            }

                            final_texture = pp.get_texture();
                            final_box = CBox::from_pos_size(
                                Vector2D::default(),
                                pmonitor.transformed_size.get(),
                            );
                            post_process_fbs.push(pp);
                            final_cm_complete = true;
                        } else {
                            log!(
                                Err,
                                "Failed to acquire a work buffer for final color management"
                            );
                        }
                    }

                    if !needs_cm || final_cm_complete {
                        let pp = renderer.get_work_buffer(ctx, None);
                        if pp.valid() {
                            saved_descriptions.push(pp.image_description());
                            pp.set_image_description(pmonitor.image_description.get());

                            {
                                let _guard = renderer.bind_temp_fb(ctx, pp.clone());
                                if let Some(vfb) = vk_framebuffer_of(&pp) {
                                    vfb.clear_after_invalidation();
                                }
                                renderer.set_projection_type(ctx, RenderProjectionType::Monitor);
                                ctx.data.borrow_mut().transform_damage = false;
                                ctx.vk.borrow_mut().apply_final_shader = true;
                                self.render_texture(
                                    ctx,
                                    final_texture.clone(),
                                    &final_box,
                                    TextureRenderData {
                                        final_monitor_cm: true,
                                        ..Default::default()
                                    },
                                );
                                ctx.vk.borrow_mut().apply_final_shader = false;
                            }

                            final_texture = pp.get_texture();
                            final_box = CBox::from_pos_size(
                                Vector2D::default(),
                                pmonitor.transformed_size.get(),
                            );
                            post_process_fbs.push(pp);
                        } else {
                            log!(
                                Err,
                                "Failed to acquire a work buffer for the final screen shader"
                            );
                        }
                    }
                }

                let out_fb = ctx.data.borrow().out_fb.clone();
                renderer.bind_fb(ctx, out_fb);
                let ps = pmonitor.pixel_size.get();
                self.set_viewport(0, 0, ps.x as i32, ps.y as i32);
                renderer.set_projection_type(ctx, RenderProjectionType::Output);
                ctx.data.borrow_mut().transform_damage = true;

                if needs_cm && !final_cm_complete {
                    self.render_texture(
                        ctx,
                        final_texture,
                        &final_box,
                        TextureRenderData {
                            final_monitor_cm: true,
                            ..Default::default()
                        },
                    );
                } else {
                    self.render_texture_primitive(ctx, final_texture, &final_box);
                }

                for (fb, desc) in post_process_fbs.iter().zip(saved_descriptions) {
                    fb.set_image_description(desc);
                }

                self.blend(true);

                renderer.set_projection_type(ctx, RenderProjectionType::Monitor);
                ctx.data.borrow_mut().transform_damage = false;
            }

            ctx.data.borrow_mut().use_nearest_neighbor = false;
            ctx.vk.borrow_mut().apply_final_shader = false;
        } else {
            // A frame that draws into its target directly has no copy for screen sharing or
            // mirrored outputs to keep the deferred elements out of: they go in as they are.
            renderer.draw_deferred_elements(ctx);
        }

        // Release the targets before finding unused work buffers to invalidate.
        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.current_fb = Sp::null();
            data.main_fb = Sp::null();
            data.out_fb = Sp::null();
        }
        // invalidate our render FBs to signal to the driver we don't need them anymore
        pmonitor.resources().pin().for_each_unused_fb(
            &|fb| {
                fb.bind();
                if let Some(vfb) = vk_framebuffer_of(&fb) {
                    vfb.invalidate(&[
                        ATTACHMENT_DEPTH_STENCIL,
                        crate::render::vk::vk_framebuffer::ATTACHMENT_COLOR,
                    ]);
                }
            },
            false,
        );
    }

    /// The vertex modules and the shader table; fragment programs are made on first use
    /// (`get_shader_variant`).
    pub fn init_shaders(&self, path: &str) -> bool {
        let pcm = config_int("render:cm_enabled");
        let _ = path; // no override directory: the SPIR-V is embedded.

        let shaders = match PreparedShaders::new(&self.context) {
            Ok(s) => s,
            Err(e) => {
                if !self.shaders_initialized.get() {
                    log!(Err, "Shaders initialization failed: {}", e);
                } else {
                    log!(Err, "Shaders update failed: {}", e);
                }
                return false;
            }
        };
        self.cm_supported.set(pcm != 0);

        self.shaders.set(Some(Rc::new(shaders)));
        self.shaders_initialized.set(true);

        log!(Debug, "Shaders initialized successfully.");
        true
    }

    /// Compiles the user's screen shader through `render::screen_shader` (docs/PICTURE.md section
    /// "User screen shaders").
    pub fn apply_screen_shader(&self, path: &str) {
        use crate::render::screen_shader::{ScreenShaderUniform, compile, read};

        let pdt = config_int("debug:damage_tracking");

        let old = self.final_screen_shader.borrow_mut().take();
        drop(old);

        if path.is_empty() || path == hyperwm_config::macros::STRVAL_EMPTY {
            return;
        }

        let main_config_path = crate::config::config_manager::mgr()
            .map(|m| m.get_main_config_path())
            .unwrap_or_default();
        let abs_path = crate::helpers::misc_functions::absolute_path(path, &main_config_path);

        let source = match read(std::path::Path::new(&abs_path)) {
            Ok(s) => s,
            Err(e) => {
                queue_error(e.to_string());
                return;
            }
        };

        let compiled = match compile(&source) {
            Ok(c) => c,
            Err(e) => {
                // Error will have been sent by now by the underlying cause
                queue_error(e.to_string());
                return;
            }
        };

        let shader = match Shader::new(&self.context, "screen shader", &compiled.spirv) {
            Ok(s) => Rc::new(s),
            Err(e) => {
                queue_error(format!("Screen shader: {e}"));
                return;
            }
        };

        let renderer = G_RENDERER.pin();
        if compiled.uses(ScreenShaderUniform::Time) {
            shader.set_initial_time(renderer.global_timer.borrow().get_seconds());
        }

        let crashing = renderer.crashing_in_progress.get();
        for uniform in ScreenShaderUniform::REQUIRE_NO_DAMAGE {
            // Allow glitch shader to use time uniform whighout damage tracking
            if uniform == ScreenShaderUniform::Time && crashing {
                continue;
            }
            if pdt == 0 || !compiled.uses(uniform) {
                continue;
            }
            // The screen shader uses the uniform
            // Since the screen shader could change every frame, damage tracking *needs* to be disabled
            queue_error(format!(
                "Screen shader: Screen shader uses uniform '{}', which requires debug:damage_tracking to be switched off.\nWARNING:(Disabling damage tracking will *massively* increase GPU utilization!",
                uniform.name()
            ));
        }

        *self.final_screen_shader.borrow_mut() = Some(ScreenShader { shader, compiled });
    }

    pub fn blend(&self, enabled: bool) {
        self.blend.set(enabled);
    }

    pub fn blend_enabled(&self) -> bool {
        self.blend.get()
    }

    pub fn disable_scissor(&self) {
        self.scissor_box.set(None);
    }

    pub fn scissor(&self, ctx: &RenderContext, box_: &CBox, transform: bool) {
        let monitor = ctx.data.borrow().monitor.clone();
        let Some(pmonitor) = monitor.try_pin() else {
            rassert!(false, "Tried to scissor without begin()!");
            return;
        };

        if transform {
            let mut b = *box_;
            let tr = invert_transform(transform_from_wl(pmonitor.transform.get()));
            let ts = pmonitor.transformed_size.get();
            b.transform(tr, ts.x, ts.y);
            self.scissor_box.set(Some(b));
            return;
        }

        self.scissor_box.set(Some(*box_));
    }

    pub fn scissor_pixman(
        &self,
        ctx: &RenderContext,
        b: Option<&hyperwm_utils::math::PixmanBox32>,
        transform: bool,
    ) {
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to scissor without begin()!"
        );

        let Some(b) = b else {
            self.scissor_box.set(None);
            return;
        };

        let new_box = CBox::new(
            b.x1 as f64,
            b.y1 as f64,
            (b.x2 - b.x1) as f64,
            (b.y2 - b.y1) as f64,
        );

        self.scissor(ctx, &new_box, transform);
    }

    pub fn scissor_xywh(
        &self,
        ctx: &RenderContext,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        transform: bool,
    ) {
        let b = CBox::new(x as f64, y as f64, w as f64, h as f64);
        self.scissor(ctx, &b, transform);
    }

    /// Draws `prepared` once per rectangle of `region` with it as scissor
    /// (one scissored draw per rectangle).
    fn draw_region(&self, ctx: &RenderContext, region: &Region, prepared: &PreparedDraw) {
        let transform = ctx.data.borrow().transform_damage;
        region.for_each_rect(|rect| {
            self.scissor_pixman(ctx, Some(rect), transform);
            self.draw_arrays(prepared);
        });
    }

    pub fn render_rect(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        color: &ColorRgba,
        data: RectRenderData,
    ) {
        let mut data = data;
        if data.damage.is_none() {
            data.damage = Some(ctx.data.borrow().damage.clone());
        }

        if data.blur {
            self.render_rect_with_blur_internal(ctx, box_, color, &data);
        } else {
            self.render_rect_with_damage_internal(ctx, box_, color, &data);
        }
    }

    fn render_rect_with_blur_internal(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        col: &ColorRgba,
        data: &RectRenderData,
    ) {
        if data.damage.as_ref().is_none_or(|d| d.empty()) {
            return;
        }

        let mut damage = ctx.data.borrow().damage.clone();
        damage.intersect(&Region::from_box(box_));

        let render_modif = ctx.data.borrow().render_modif.clone();
        let mut pattern_box = data.blur_pattern_box.unwrap_or(*box_);
        render_modif.apply_to_box(&mut pattern_box);
        let mut shape_box = *box_;
        render_modif.apply_to_box(&mut shape_box);
        let shape = if shape_box.rot.abs() < 0.0001 {
            Some(crate::render::blur::provider::BlurShape {
                box_: shape_box,
                radius: (data.round as f32).max(0.0),
                rounding_power: data.rounding_power,
            })
        } else {
            None
        };
        let renderer = G_RENDERER.pin();
        let use_precomputed_blur =
            data.xray && !renderer.backend.blur_provider_requires_live_blur(&renderer);
        let blurred_fb = if use_precomputed_blur {
            Sp::null()
        } else {
            renderer.blur_main_framebuffer(
                ctx,
                data.blur_a,
                &damage,
                &crate::render::blur::provider::BlurContext {
                    pattern_box: Some(pattern_box),
                    owner: data.blur_owner.clone(),
                    shape,
                    workspace_presentation: data.workspace_presentation,
                },
            )
        };
        let blurred_bg = if use_precomputed_blur {
            renderer.get_blur_texture(ctx)
        } else if blurred_fb.valid() {
            blurred_fb.get_texture()
        } else {
            Sp::null()
        };
        if !blurred_bg.valid() {
            self.render_rect_with_damage_internal(ctx, box_, col, data);
            return;
        }

        let saved_render_modif = ctx.data.borrow().render_modif.clone();
        ctx.data.borrow_mut().render_modif = Default::default(); // fix shit

        let blur_uv = resolve_blur_uv(box_, &blurred_bg.texture_base().size.get());

        self.render_texture(
            ctx,
            blurred_bg,
            box_,
            TextureRenderData {
                damage: Some(damage),
                a: data.blur_a,
                round: data.round,
                rounding_power: data.rounding_power,
                allow_custom_uv: true,
                allow_dim: false,
                no_aa: false,
                primary_surface_uv_top_left: blur_uv.pos(),
                primary_surface_uv_bottom_right: blur_uv.pos() + blur_uv.size(),
                ..Default::default()
            },
        );
        ctx.data.borrow_mut().render_modif = saved_render_modif;

        self.render_rect_with_damage_internal(ctx, box_, col, data);
    }

    fn render_rect_with_damage_internal(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        col: &ColorRgba,
        data: &RectRenderData,
    ) {
        rassert!(
            box_.w > 0.0 && box_.h > 0.0,
            "Tried to render rect with width/height < 0!"
        );
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render rect without begin()!"
        );

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        let renderer = G_RENDERER.pin();
        let gl_matrix = renderer.project_box_to_target(ctx, &new_box, None);

        let features = (if data.round > 0 {
            crate::render::shader_loader::SH_FEAT_ROUNDING
        } else {
            0
        }) | global_features(ctx);
        let Some(shader) = self.get_shader_variant(
            FragShader::Quad,
            &ShaderVariant {
                features,
                ..Default::default()
            },
        ) else {
            return;
        };

        // premultiply the color as well as we don't work with straight alpha
        let premultiplied = ColorRgba::new(
            (col.r * col.a) as f32,
            (col.g * col.a) as f32,
            (col.b * col.a) as f32,
            col.a as f32,
        );
        let converted = renderer.get_converted_color(ctx, &premultiplied);

        let top_left = new_box.pos();
        let full_size = new_box.size();

        let params = QuadParams {
            color_srgb: [
                premultiplied.r as f32,
                premultiplied.g as f32,
                premultiplied.b as f32,
                premultiplied.a as f32,
            ],
            // Rounded corners
            top_left: [top_left.x as f32, top_left.y as f32],
            full_size: [full_size.x as f32, full_size.y as f32],
            radius: data.round as f32,
            rounding_power: data.rounding_power,
            flags: if data.round > 0 { QUAD_ROUNDING } else { 0 },
            _pad0: 0.0,
        };
        let push = tex_push(
            &gl_matrix,
            [
                converted.r as f32,
                converted.g as f32,
                converted.b as f32,
                converted.a as f32,
            ],
            FULL_UV,
        );
        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror: features & SH_FEAT_MIRROR != 0,
            params: params.as_bytes(),
            textures: [None, None, None, None],
            sampler: SamplerState::default(),
            cm: None,
            push,
            mesh: None,
            blend: None,
        }) else {
            return;
        };

        let clip_box = ctx.data.borrow().clip_box;
        let damage = data.damage.clone().unwrap_or_default();
        if clip_box.w != 0.0 && clip_box.h != 0.0 {
            let mut damage_clip = Region::from_rect(clip_box.x, clip_box.y, clip_box.w, clip_box.h);
            damage_clip.intersect(&damage);

            if !damage_clip.empty() {
                self.draw_region(ctx, &damage_clip, &prepared);
            }
        } else {
            self.draw_region(ctx, &damage, &prepared);
        }

        self.disable_scissor();
    }

    pub fn render_texture(
        &self,
        ctx: &RenderContext,
        tex: Sp<dyn ITexture>,
        box_: &CBox,
        data: TextureRenderData,
    ) {
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render texture without begin()!"
        );

        let mut data = data;
        if data.damage.is_none() {
            if ctx.data.borrow().damage.empty() {
                return;
            }

            data.damage = Some(ctx.data.borrow().damage.clone());
        }

        if data.blur && !data.force_blur_blend {
            self.render_texture_with_blur_internal(ctx, tex, box_, &data);
        } else {
            self.render_texture_internal(ctx, tex, box_, &data);
        }

        self.disable_scissor();
    }

    /// The block (and the ICC LUT) a draw binds.
    fn cm_uniforms(
        &self,
        _image_description: &PImageDescription,
        target_image_description: &PImageDescription,
        settings: &CmSettings,
    ) -> CmBlock {
        let vk_settings = vk_cm_settings(settings);
        let target = target_image_description.pin();
        let icc = &target.value().icc;
        if !icc.present {
            (
                hyperwm_vulkan::cm::CmUniforms::from_settings(&vk_settings),
                None,
            )
        } else {
            (
                hyperwm_vulkan::cm::CmUniforms::from_settings_icc(
                    &vk_settings,
                    icc.lut_size as f32,
                ),
                texture_res(&icc.lut_texture),
            )
        }
    }

    fn cm_uniforms_ctx(
        &self,
        ctx: &RenderContext,
        image_description: &PImageDescription,
        target_image_description: &PImageDescription,
        modify_sdr: bool,
        sdr_min_luminance: f32,
        sdr_max_luminance: i32,
    ) -> CmBlock {
        let surface = ctx.data.borrow().surface.clone();
        let settings = G_RENDERER.pin().get_cm_settings(
            ctx,
            image_description.clone(),
            target_image_description.clone(),
            if surface.valid() {
                surface.lock()
            } else {
                Sp::null()
            },
            modify_sdr,
            sdr_min_luminance,
            sdr_max_luminance,
            false,
        );
        self.cm_uniforms(image_description, target_image_description, &settings)
    }

    fn cm_uniforms_work_buffer(
        &self,
        ctx: &RenderContext,
        image_description: &PImageDescription,
    ) -> CmBlock {
        let pmonitor = ctx.data.borrow().monitor.lock();
        let wb = G_RENDERER.pin().work_buffer_image_description(ctx);
        self.cm_uniforms_ctx(
            ctx,
            image_description,
            &wb,
            true,
            pmonitor.sdr_min_luminance.get(),
            pmonitor.sdr_max_luminance.get(),
        )
    }

    /// The final shader (the user's screen shader, the crash glitch, or passthrough) and its block.
    fn render_screen_shader_internal(
        &self,
        ctx: &RenderContext,
    ) -> Option<(Rc<Shader>, Vec<u8>, bool)> {
        use crate::render::screen_shader::ScreenShaderUniform as U;

        let pdt = config_int("debug:damage_tracking");
        let pcursortimeout = config_float("cursor:inactive_timeout");

        let renderer = G_RENDERER.pin();
        let crashing = renderer.crashing_in_progress.get();
        let pmonitor = ctx.data.borrow().monitor.lock();

        if crashing {
            let shader = self.get_shader_variant(FragShader::Glitch, &ShaderVariant::default())?;
            let ts = pmonitor.transformed_size.get();
            let params = crate::render::vk::shader_layouts::GlitchParams {
                time: renderer.global_timer.borrow().get_seconds() - shader.initial_time(),
                distort: renderer.crashing_distort.get(),
                full_size: [ts.x as f32, ts.y as f32],
            };
            return Some((shader, params.as_bytes().to_vec(), false));
        }

        let screen = self.final_screen_shader.borrow();
        let Some(screen) = screen.as_ref() else {
            let shader =
                self.get_shader_variant(FragShader::PassthruRgba, &ShaderVariant::default())?;
            return Some((shader, Vec::new(), false));
        };

        let mut block = vec![0u8; screen.compiled.block_size as usize];
        let put_f32 = |block: &mut Vec<u8>, u: U, values: &[f32]| {
            for f in screen.compiled.fields.iter().filter(|f| f.uniform == u) {
                let mut off = f.offset as usize;
                for v in values {
                    if off + 4 > block.len() || off + 4 > (f.offset + f.size) as usize {
                        break;
                    }
                    block[off..off + 4].copy_from_slice(&v.to_ne_bytes());
                    off += 4;
                }
            }
        };
        let put_i32 = |block: &mut Vec<u8>, u: U, v: i32| {
            for f in screen.compiled.fields.iter().filter(|f| f.uniform == u) {
                let off = f.offset as usize;
                if off + 4 <= block.len() {
                    block[off..off + 4].copy_from_slice(&v.to_ne_bytes());
                }
            }
        };
        // Arrays in std140 have a 16-byte stride per element.
        let put_array = |block: &mut Vec<u8>, u: U, elements: &[Vec<f32>]| {
            for f in screen.compiled.fields.iter().filter(|f| f.uniform == u) {
                for (i, e) in elements.iter().enumerate() {
                    let mut off = f.offset as usize + i * 16;
                    for v in e {
                        if off + 4 > block.len() || off + 4 > (f.offset + f.size) as usize {
                            break;
                        }
                        block[off..off + 4].copy_from_slice(&v.to_ne_bytes());
                        off += 4;
                    }
                }
            }
        };

        let shader = screen.shader.clone();
        if pdt == 0 {
            put_f32(
                &mut block,
                U::Time,
                &[renderer.global_timer.borrow().get_seconds() - shader.initial_time()],
            );
        } else {
            put_f32(&mut block, U::Time, &[0.0]);
        }

        let ts = pmonitor.transformed_size.get();
        put_i32(&mut block, U::WlOutput, pmonitor.id.get() as i32);
        put_f32(&mut block, U::FullSize, &[ts.x as f32, ts.y as f32]);
        put_f32(&mut block, U::PointerInactiveTimeout, &[pcursortimeout]);
        put_i32(
            &mut block,
            U::PointerHidden,
            i32::from(renderer.cursor_hidden_by_condition.get()),
        );
        let killing = crate::managers::input::input_manager::G_INPUT_MANAGER
            .try_pin()
            .is_some_and(|im| {
                im.get_click_mode()
                    == crate::managers::input::input_manager::ClickBehaviorMode::Kill
            });
        put_i32(&mut block, U::PointerKilling, i32::from(killing));
        let (shape, shape_previous, switch_time) = {
            let d = renderer.last_cursor_data.borrow();
            (
                d.shape as i32,
                d.shape_previous as i32,
                d.switched_timer.get_seconds(),
            )
        };
        put_i32(&mut block, U::PointerShape, shape);
        put_i32(&mut block, U::PointerShapePrevious, shape_previous);
        put_f32(
            &mut block,
            U::PointerSize,
            &[crate::pointer::cursor::cursor_manager::mgr()
                .try_pin()
                .map_or(0.0, |m| m.get_scaled_size())],
        );

        if pdt == 0 {
            let pos = crate::pointer::pointer_manager::mgr()
                .pin()
                .untransformed_position();
            let p = (pos - pmonitor.position.get()) * pmonitor.scale.get() as f64;
            put_f32(
                &mut block,
                U::PointerPosition,
                &[(p.x / ts.x) as f32, (p.y / ts.y) as f32],
            );

            let history = self.pressed.borrow();
            let pressed_pos: Vec<Vec<f32>> = history
                .positions
                .iter()
                .map(|vec| {
                    let p = (*vec - pmonitor.position.get()) * pmonitor.scale.get() as f64;
                    vec![(p.x / ts.x) as f32, (p.y / ts.y) as f32]
                })
                .collect();
            put_array(&mut block, U::PointerPressedPositions, &pressed_pos);

            let pressed_time: Vec<Vec<f32>> = history
                .timers
                .iter()
                .map(|t| vec![t.elapsed().as_secs_f32()])
                .collect();
            put_array(&mut block, U::PointerPressedTimes, &pressed_time);

            put_i32(&mut block, U::PointerPressedKilled, history.killed);
            put_i32(&mut block, U::PointerPressedTouched, history.touched);

            put_f32(
                &mut block,
                U::PointerLastActive,
                &[crate::managers::input::input_manager::G_INPUT_MANAGER
                    .try_pin()
                    .map_or(0.0, |im| im.last_cursor_movement.borrow().get_seconds())],
            );
            put_f32(&mut block, U::PointerSwitchTime, &[switch_time]);
        } else {
            put_f32(&mut block, U::PointerPosition, &[0.0, 0.0]);
            // the pressed history stays zero
            put_i32(&mut block, U::PointerPressedKilled, 0);
            put_f32(&mut block, U::PointerLastActive, &[0.0]);
            put_f32(&mut block, U::PointerSwitchTime, &[0.0]);
        }

        Some((shader, block, true))
    }

    /// The surface program's variant, block and CM for a texture draw.
    fn render_to_fb_internal(
        &self,
        ctx: &RenderContext,
        tex: &Sp<dyn ITexture>,
        data: &TextureRenderData,
        tex_type: TextureType,
        new_box: &CBox,
    ) -> Option<SurfaceDraw> {
        let penablecm = config_int("render:cm_enabled");
        let pblend = config_int("render:use_shader_blur_blend");

        let alpha = data.a.clamp(0.0, 1.0);

        let mut shader_features: ShaderFeatureFlags = 0;

        match tex_type {
            TextureType::Rgba => shader_features |= SH_FEAT_RGBA,
            TextureType::Rgbx => shader_features &= !SH_FEAT_RGBA,
            // TODO set correct features
            TextureType::External => {
                // The external texture kind has no module (it is never reached); drawn as RGBA.
                shader_features |= SH_FEAT_RGBA;
            }
            _ => rassert!(false, "unsupported texture type!"),
        }

        let current_window = ctx.data.borrow().current_window.clone();
        if data.final_monitor_cm
            || current_window
                .try_pin()
                .is_some_and(|w| w.rule_applicator.rgbx().borrow().value_or_default())
        {
            shader_features &= !SH_FEAT_RGBA;
        }

        let surface = ctx.data.borrow().surface.clone();
        let renderer = G_RENDERER.pin();
        let work_buffer_image_description = renderer.work_buffer_image_description(ctx);
        let pmonitor = ctx.data.borrow().monitor.lock();

        // chosenSdrEotf contains the valid eotf for this display

        let source_image_description = {
            let tex_desc = tex.texture_base().image_description.get();
            if tex_desc.valid() {
                tex_desc
            } else if let Some(s) = surface.try_pin()
                && let Some(cm) = s.color_management.get().try_pin()
            {
                // if valid CM surface, use that as a source
                // HyperWM (docs/PICTURE.md): the description the surface
                // holds, not a copy looked up again in the registry on every
                // draw (upstream rebuilds it from its data).
                cm.description()
            } else if data.cm_back_to_srgb {
                work_buffer_image_description.clone()
            } else if data.final_monitor_cm {
                // otherwise, if we are CM'ing back into source, use chosen, because that's what our work buffer is in
                // the same applies to the final monitor CM
                work_buffer_image_description.clone()
            } else {
                // otherwise, default
                get_default_image_description()
            }
        };

        let target_image_description = {
            let current_fb = ctx.data.borrow().current_fb.clone();
            let fb_desc = if current_fb.valid() {
                current_fb.image_description()
            } else {
                PImageDescription::null()
            };
            if fb_desc.valid() {
                fb_desc
            } else if data.cm_back_to_srgb {
                // if we are CM'ing back, use default sRGB
                get_default_image_description()
            } else if data.final_monitor_cm {
                // for final CM, use the target description
                pmonitor.image_description.get()
            } else {
                // otherwise, use chosen, we're drawing into the work buffer
                work_buffer_image_description.clone()
            }
        };

        if data.blur && data.blurred_bg.valid() && (pblend != 0 || data.force_blur_blend) {
            shader_features |= SH_FEAT_BLUR;
        }

        if data.blur
            && data.blurred_bg.valid()
            && data.blur_alpha_matte.valid()
            && (pblend != 0 || data.force_blur_blend)
        {
            shader_features |= SH_FEAT_BLUR_MATTE;
        }

        if data.blur_proportional {
            shader_features |= SH_FEAT_BLUR_PROPORTIONAL;
        }

        if data.force_blur_blend {
            shader_features |= SH_FEAT_BLUR_ALPHA_MASK;
        }

        if data.motion_blur.enabled {
            shader_features |= SH_FEAT_MOTION_BLUR;
        }

        if data.discard_active {
            shader_features |= SH_FEAT_DISCARD;
        }

        let explicit_scene = ctx
            .scene_resources()
            .try_deref()
            .is_some_and(|r| r.buffer_description().is_some());
        let skip_cm = penablecm == 0
            || !self.cm_supported.get() /* CM unsupported or disabled */
            || (!explicit_scene && pmonitor.does_no_shader_cm()) /* monitor-only optimization */
            || !source_image_description.pin().needs_cm(&target_image_description) /* Source and target have matching image descriptions */;

        if pmonitor.needs_a_copy_fb() {
            log!(Trace, "CM: render to FB skip={}", skip_cm);
        }

        let window = current_window.try_pin();
        if data.allow_dim
            && let Some(w) = &window
            && (w.presentation().not_responding_tint() > 0.0
                || w.presentation().dim_percent() > 0.0)
        {
            shader_features |= SH_FEAT_TINT;
        }

        if data.round > 0 {
            shader_features |= SH_FEAT_ROUNDING;
        }

        let mut cm = None;
        let shader = if !skip_cm {
            let settings = renderer.get_cm_settings(
                ctx,
                source_image_description.clone(),
                target_image_description.clone(),
                if surface.valid() {
                    surface.lock()
                } else {
                    Sp::null()
                },
                true,
                pmonitor.sdr_min_luminance.get(),
                pmonitor.sdr_max_luminance.get(),
                true,
            );

            shader_features |= SH_FEAT_CM;

            if target_image_description.pin().value().icc.present {
                shader_features |= SH_FEAT_ICC;
            } else {
                if settings.needs_tonemap {
                    shader_features |= SH_FEAT_TONEMAP;
                    if settings.tonemap_mode == 3 {
                        shader_features |= SH_FEAT_ALT_TONEMAP;
                    }
                }

                if !data.final_monitor_cm && settings.needs_sdr_mod {
                    shader_features |= SH_FEAT_SDR_MOD;
                }
            }

            let s = self.get_shader_variant(
                FragShader::Surface,
                &ShaderVariant {
                    features: shader_features | global_features(ctx),
                    source_tf: settings.source_tf,
                    target_tf: settings.target_tf,
                },
            );

            cm = Some(self.cm_uniforms(
                &source_image_description,
                &target_image_description,
                &settings,
            ));
            s
        } else {
            self.get_shader_variant(
                FragShader::Surface,
                &ShaderVariant {
                    features: shader_features | global_features(ctx),
                    ..Default::default()
                },
            )
        }?;

        let mut params = SurfaceParams {
            alpha,
            ..Default::default()
        };
        let mut flags = 0;
        if shader_features & SH_FEAT_RGBA != 0 {
            flags |= SURFACE_RGBA;
            // HyperWM: an image of the shell whose colour is not premultiplied.
            if hyperwm_utils::memory::dynamic_pointer_cast::<VkTexture, _>(tex)
                .try_deref()
                .is_some_and(|t| t.straight_alpha.get())
            {
                flags |= SURFACE_STRAIGHT_ALPHA;
            }
        }

        if shader_features & SH_FEAT_BLUR != 0 {
            let bluruv = resolve_blur_uv(new_box, &data.blurred_bg.texture_base().size.get());

            flags |= SURFACE_BLUR;
            params.blur_alpha = data.blur_a;
            params.uv_offset = [bluruv.x as f32, bluruv.y as f32];
            params.uv_size = [bluruv.w as f32, bluruv.h as f32];
        }

        if shader_features & SH_FEAT_BLUR_MATTE != 0 {
            flags |= SURFACE_BLUR_MATTE;
        }
        if shader_features & SH_FEAT_BLUR_ALPHA_MASK != 0 {
            flags |= SURFACE_BLUR_ALPHA_MASK;
        }
        if shader_features & SH_FEAT_BLUR_PROPORTIONAL != 0 {
            flags |= SURFACE_BLUR_PROPORTIONAL;
        }

        if data.discard_active {
            if data.discard_mode & DISCARD_OPAQUE != 0 {
                flags |= SURFACE_DISCARD_OPAQUE;
            }
            if data.discard_mode & DISCARD_ALPHA != 0 {
                flags |= SURFACE_DISCARD_ALPHA;
            }
            params.tint[3] = data.discard_opacity;
        }

        let top_left = new_box.pos();
        let full_size = new_box.size();
        // Rounded corners
        params.top_left = [top_left.x as f32, top_left.y as f32];
        params.full_size = [full_size.x as f32, full_size.y as f32];
        params.radius = data.round as f32;
        params.rounding_power = data.rounding_power;
        if data.round > 0 {
            flags |= SURFACE_ROUNDING;
        }

        if data.motion_blur.enabled {
            let mut motion_prev = data.motion_blur.previous;
            let mut motion_curr = data.motion_blur.current;
            let motion_source = data.motion_blur.source;
            let render_modif = ctx.data.borrow().render_modif.clone();
            render_modif.apply_to_box(&mut motion_prev);
            render_modif.apply_to_box(&mut motion_curr);

            flags |= SURFACE_MOTION_BLUR;
            params.motion_prev_box = [
                motion_prev.x as f32,
                motion_prev.y as f32,
                motion_prev.w as f32,
                motion_prev.h as f32,
            ];
            params.motion_curr_box = [
                motion_curr.x as f32,
                motion_curr.y as f32,
                motion_curr.w as f32,
                motion_curr.h as f32,
            ];
            params.motion_source_box = [
                motion_source.x as f32,
                motion_source.y as f32,
                motion_source.w as f32,
                motion_source.h as f32,
            ];
            params.motion_source_tex_origin = [
                data.motion_blur.source_tex_origin.x as f32,
                data.motion_blur.source_tex_origin.y as f32,
            ];
            params.motion_source_tex_size = [
                data.motion_blur.source_tex_size.x as f32,
                data.motion_blur.source_tex_size.y as f32,
            ];
            params.motion_samples = data.motion_blur.samples;
        }

        if data.allow_dim
            && let Some(w) = &window
        {
            let tint = w.presentation().not_responding_tint();
            let dim = w.presentation().dim_percent();
            if tint > 0.0 {
                flags |= SURFACE_TINT;
                params.tint[0] = 1.0 - tint;
                params.tint[1] = 1.0 - tint;
                params.tint[2] = 1.0 - tint;
            } else if dim > 0.0 {
                flags |= SURFACE_TINT;
                params.tint[0] = 1.0 - dim;
                params.tint[1] = 1.0 - dim;
                params.tint[2] = 1.0 - dim;
            }
        }

        params.flags = flags;
        Some((
            shader,
            params,
            cm,
            global_features(ctx) & SH_FEAT_MIRROR != 0,
        ))
    }

    /// The sampler state of a texture draw (the wrap
    /// and filter modes).
    fn texture_sampler(
        &self,
        ctx: &RenderContext,
        tex: &Sp<dyn ITexture>,
        wrap_x: u8,
        wrap_y: u8,
    ) -> SamplerState {
        let nearest_tex = hyperwm_utils::memory::dynamic_pointer_cast::<VkTexture, _>(tex)
            .try_deref()
            .is_some_and(|t| t.nearest.get());
        SamplerState {
            nearest: ctx.data.borrow().use_nearest_neighbor || nearest_tex,
            wrap_x,
            wrap_y,
        }
    }

    fn render_texture_internal(
        &self,
        ctx: &RenderContext,
        tex: Sp<dyn ITexture>,
        box_: &CBox,
        data: &TextureRenderData,
    ) {
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render texture without begin()!"
        );
        rassert!(tex.valid(), "Attempted to draw nullptr texture!");
        rassert!(tex.ok(), "Attempted to draw invalid texture!");

        let damage = data.damage.clone().unwrap_or_default();
        if damage.empty() {
            return;
        }

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        // get the needed transform for this texture
        // wl_surface::set_buffer_transform: "The compositor applies the inverse of this transformation whenever it uses the buffer contents."
        let transform = invert_transform(tex.texture_base().transform.get());

        let renderer = G_RENDERER.pin();
        let gl_matrix = renderer.project_box_to_target(ctx, &new_box, Some(transform));

        let use_screen_shader = ctx.vk.borrow().apply_final_shader;

        let sampler = self.texture_sampler(ctx, &tex, data.wrap_x, data.wrap_y);

        let tex_type = hyperwm_utils::memory::dynamic_pointer_cast::<VkTexture, _>(&tex)
            .try_deref()
            .map_or(TextureType::Rgba, |t| t.type_.get());

        let mut textures: [Option<Rc<ImageRes>>; 4] = [texture_res(&tex), None, None, None];
        let (shader, params, cm, mirror) = if use_screen_shader {
            let Some((shader, block, _)) = self.render_screen_shader_internal(ctx) else {
                return;
            };
            (shader, block, None, false)
        } else {
            let Some((shader, params, cm, mirror)) =
                self.render_to_fb_internal(ctx, &tex, data, tex_type, &new_box)
            else {
                return;
            };
            if params.flags & SURFACE_BLUR != 0 {
                textures[1] = texture_res(&data.blurred_bg);
            }
            if params.flags & SURFACE_BLUR_MATTE != 0 {
                textures[2] = texture_res(&data.blur_alpha_matte);
            }
            (shader, params.as_bytes().to_vec(), cm, mirror)
        };

        let customuv =
            data.allow_custom_uv && data.primary_surface_uv_top_left != Vector2D::new(-1.0, -1.0);
        let uv = if customuv {
            [
                data.primary_surface_uv_top_left.x as f32,
                data.primary_surface_uv_top_left.y as f32,
                data.primary_surface_uv_bottom_right.x as f32,
                data.primary_surface_uv_bottom_right.y as f32,
            ]
        } else {
            FULL_UV
        };
        let push = tex_push(&gl_matrix, [0.0; 4], uv);

        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror,
            params: &params,
            textures,
            sampler,
            cm,
            push,
            mesh: None,
            blend: None,
        }) else {
            return;
        };

        let clip_box = ctx.data.borrow().clip_box;
        if !clip_box.empty() || !data.clip_region.empty() {
            let mut damage_clip = Region::from_box(&clip_box);

            if !data.clip_region.empty() {
                if clip_box.empty() {
                    damage_clip = data.clip_region.clone();
                } else {
                    damage_clip.intersect(&data.clip_region);
                }
            }

            damage_clip.intersect(&damage);

            if !damage_clip.empty() {
                self.draw_region(ctx, &damage_clip, &prepared);
            }
        } else {
            self.draw_region(ctx, &damage, &prepared);
        }
    }

    pub fn render_texture_mesh(
        &self,
        ctx: &RenderContext,
        tex: Sp<dyn ITexture>,
        box_: &CBox,
        vertices: &[MeshRenderVertex],
        data: TextureRenderData,
    ) {
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render texture mesh without begin()!"
        );
        rassert!(tex.valid(), "Attempted to draw nullptr texture mesh!");
        rassert!(tex.ok(), "Attempted to draw invalid texture mesh!");

        let Some(damage) = data.damage.clone() else {
            return;
        };
        if damage.empty() || vertices.is_empty() {
            return;
        }

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        let transform = tex.texture_base().transform.get();

        let gl_matrix = G_RENDERER
            .pin()
            .project_box_to_target(ctx, &new_box, Some(transform));

        let sampler = self.texture_sampler(ctx, &tex, data.wrap_x, data.wrap_y);
        let tex_type = hyperwm_utils::memory::dynamic_pointer_cast::<VkTexture, _>(&tex)
            .try_deref()
            .map_or(TextureType::Rgba, |t| t.type_.get());

        let Some((shader, params, cm, mirror)) =
            self.render_to_fb_internal(ctx, &tex, &data, tex_type, &new_box)
        else {
            return;
        };
        let mut textures: [Option<Rc<ImageRes>>; 4] = [texture_res(&tex), None, None, None];
        if params.flags & SURFACE_BLUR != 0 {
            textures[1] = texture_res(&data.blurred_bg);
        }
        if params.flags & SURFACE_BLUR_MATTE != 0 {
            textures[2] = texture_res(&data.blur_alpha_matte);
        }

        let push = tex_push(&gl_matrix, [0.0; 4], FULL_UV);
        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Mesh,
            mirror,
            params: params.as_bytes(),
            textures,
            sampler,
            cm,
            push,
            mesh: Some(vertices),
            blend: None,
        }) else {
            return;
        };

        let clip_box = ctx.data.borrow().clip_box;
        if !clip_box.empty() || !data.clip_region.empty() {
            let mut damage_clip = Region::from_box(&clip_box);

            if !data.clip_region.empty() {
                if clip_box.empty() {
                    damage_clip = data.clip_region.clone();
                } else {
                    damage_clip.intersect(&data.clip_region);
                }
            }

            if !damage_clip.empty() {
                self.draw_region(ctx, &damage_clip, &prepared);
            }
        } else {
            self.draw_region(ctx, &damage, &prepared);
        }
    }

    pub fn render_texture_primitive(
        &self,
        ctx: &RenderContext,
        tex: Sp<dyn ITexture>,
        box_: &CBox,
    ) {
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render texture without begin()!"
        );
        rassert!(
            tex.valid() && tex.ok(),
            "Attempted to draw nullptr texture!"
        );

        if ctx.data.borrow().damage.empty() {
            return;
        }

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        // get transform
        let gl_matrix = G_RENDERER.pin().project_box_to_target(ctx, &new_box, None);

        // ensure the final blit uses the desired sampling filter
        // when cursor zoom is active we want nearest-neighbor (no anti-aliasing)
        let sampler = self.texture_sampler(ctx, &tex, WRAP_CLAMP_TO_EDGE, WRAP_CLAMP_TO_EDGE);

        let Some(shader) =
            self.get_shader_variant(FragShader::PassthruRgba, &ShaderVariant::default())
        else {
            return;
        };
        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror: false,
            params: &[],
            textures: [texture_res(&tex), None, None, None],
            sampler,
            cm: None,
            push: tex_push(&gl_matrix, [0.0; 4], FULL_UV),
            mesh: None,
            blend: None,
        }) else {
            return;
        };

        let damage = ctx.data.borrow().damage.clone();
        self.draw_region(ctx, &damage, &prepared);

        self.disable_scissor();
    }

    pub fn render_texture_matte(
        &self,
        ctx: &RenderContext,
        tex: Sp<dyn ITexture>,
        box_: &CBox,
        matte: Sp<dyn IFramebuffer>,
    ) {
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render texture without begin()!"
        );
        rassert!(
            tex.valid() && tex.ok(),
            "Attempted to draw nullptr texture!"
        );

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        // get transform
        let gl_matrix = G_RENDERER.pin().project_box_to_target(ctx, &new_box, None);

        let features = global_features(ctx);
        let Some(shader) = self.get_shader_variant(
            FragShader::Matte,
            &ShaderVariant {
                features,
                ..Default::default()
            },
        ) else {
            return;
        };

        let matte_tex = matte.get_texture();

        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror: features & SH_FEAT_MIRROR != 0,
            params: &[],
            textures: [texture_res(&tex), texture_res(&matte_tex), None, None],
            sampler: SamplerState::default(),
            cm: None,
            push: tex_push(&gl_matrix, [0.0; 4], FULL_UV),
            mesh: None,
            blend: None,
        }) else {
            return;
        };

        let damage = ctx.data.borrow().damage.clone();
        self.draw_region(ctx, &damage, &prepared);

        self.disable_scissor();
    }

    fn render_texture_with_blur_internal(
        &self,
        ctx: &RenderContext,
        tex: Sp<dyn ITexture>,
        box_: &CBox,
        data: &TextureRenderData,
    ) {
        let pmonitor = ctx.data.borrow().monitor.clone();
        rassert!(
            pmonitor.valid(),
            "Tried to render texture with blur without begin()!"
        );
        let pmonitor = pmonitor.lock();

        let pproportional = config_int("decoration:blur:proportional");
        let pblend = config_int("render:use_shader_blur_blend");
        let needs_stencil = data.discard_mode != 0
            && (!data.block_blur_optimization || (data.discard_mode & DISCARD_ALPHA) != 0);
        let shaderblend = pblend != 0 || data.force_blur_blend;
        let (primary_tl, primary_br) = {
            let d = ctx.data.borrow();
            (
                d.primary_surface_uv_top_left,
                d.primary_surface_uv_bottom_right,
            )
        };
        if !shaderblend && data.blurred_bg.valid() {
            if needs_stencil {
                self.disable_scissor(); // allow the entire window and stencil to render
                self.stencil.borrow_mut().write_mask = 0xff;
                self.clear_stencil(0);

                self.stencil.borrow_mut().enabled = true;

                {
                    let mut s = self.stencil.borrow_mut(); // leaf
                    s.compare = vk::CompareOp::ALWAYS;
                    s.reference = 1;
                    s.compare_mask = 0xff;
                    s.fail = vk::StencilOp::KEEP;
                    s.depth_fail = vk::StencilOp::KEEP;
                    s.pass = vk::StencilOp::REPLACE;
                }

                self.color_mask.set(false);

                self.render_texture(
                    ctx,
                    tex.clone(),
                    box_,
                    TextureRenderData {
                        damage: Some(ctx.data.borrow().damage.clone()),
                        a: data.a,
                        round: data.round,
                        rounding_power: data.rounding_power,
                        discard_active: true,
                        allow_custom_uv: true,
                        wrap_x: data.wrap_x,
                        wrap_y: data.wrap_y,
                        discard_mode: data.discard_mode,
                        discard_opacity: data.discard_opacity,
                        clip_region: data.clip_region.clone(),
                        current_ls: data.current_ls.clone(),
                        primary_surface_uv_top_left: primary_tl,
                        primary_surface_uv_bottom_right: primary_br,
                        ..Default::default()
                    },
                ); // discard opaque and alpha < discardOpacity

                self.color_mask.set(true);

                {
                    let mut s = self.stencil.borrow_mut(); // leaf
                    s.compare = vk::CompareOp::EQUAL;
                    s.reference = 1;
                    s.compare_mask = 0xff;
                    s.write_mask = 0x00;
                    s.fail = vk::StencilOp::KEEP;
                    s.depth_fail = vk::StencilOp::KEEP;
                    s.pass = vk::StencilOp::KEEP;
                }
            }

            // stencil done. Render everything.
            let monitor_space_box = *box_;

            let pblurignoreopacity = config_int("decoration:blur:ignore_opacity");

            // handle ext-background-effect-v1 blur region if specified
            let mut blur_clip_region = data.clip_region.clone();
            let psurface =
                crate::desktop::view::wl_surface::WlSurface::from_resource(data.surface.clone());
            if psurface.valid()
                && psurface.has_background_effect.get()
                && !psurface.blur_region.borrow().empty()
            {
                let mut protocol_blur = psurface.blur_region.borrow().copy();
                protocol_blur.intersect(&Region::from_rect(0.0, 0.0, box_.w, box_.h));
                protocol_blur.scale(pmonitor.scale.get());
                protocol_blur.translate(&box_.pos());
                ctx.data
                    .borrow()
                    .render_modif
                    .apply_to_region(&mut protocol_blur);
                if blur_clip_region.empty() {
                    blur_clip_region = protocol_blur;
                } else {
                    blur_clip_region.intersect(&protocol_blur);
                }
            }

            let render_modif = ctx.data.borrow().render_modif.enabled;
            if !data.block_blur_optimization {
                ctx.data.borrow_mut().render_modif.enabled = false;
            }

            let ts = pmonitor.transformed_size.get();
            self.render_texture_internal(
                ctx,
                data.blurred_bg.clone(),
                box_,
                &TextureRenderData {
                    damage: data.damage.clone(),
                    a: (if pblurignoreopacity != 0 {
                        data.blur_a
                    } else {
                        data.a * data.blur_a
                    }) * data.overall_a,
                    round: data.round,
                    rounding_power: data.rounding_power,
                    discard_active: false,
                    allow_custom_uv: true,
                    no_aa: false,
                    wrap_x: data.wrap_x,
                    wrap_y: data.wrap_y,
                    discard_mode: data.discard_mode,
                    discard_opacity: data.discard_opacity,
                    clip_region: blur_clip_region,
                    current_ls: data.current_ls.clone(),

                    primary_surface_uv_top_left: monitor_space_box.pos() / ts,
                    primary_surface_uv_bottom_right: (monitor_space_box.pos()
                        + monitor_space_box.size())
                        / ts,
                    ..Default::default()
                },
            );

            ctx.data.borrow_mut().render_modif.enabled = render_modif;

            if needs_stencil {
                self.stencil.borrow_mut().enabled = false;
            }
        }

        // draw window
        self.render_texture_internal(
            ctx,
            tex,
            box_,
            &TextureRenderData {
                blur: shaderblend,
                blurred_bg: data.blurred_bg.clone(),
                blur_alpha_matte: data.blur_alpha_matte.clone(),
                damage: data.damage.clone(),
                a: data.a * data.overall_a,
                round: data.round,
                rounding_power: data.rounding_power,
                blur_proportional: pproportional != 0,
                discard_active: shaderblend && needs_stencil,
                allow_custom_uv: true,
                allow_dim: true,
                no_aa: false,
                wrap_x: data.wrap_x,
                wrap_y: data.wrap_y,
                discard_mode: data.discard_mode,
                discard_opacity: data.discard_opacity,
                clip_region: data.clip_region.clone(),
                current_ls: data.current_ls.clone(),

                primary_surface_uv_top_left: primary_tl,
                primary_surface_uv_bottom_right: primary_br,
                ..Default::default()
            },
        );

        let current_fb = ctx.data.borrow().current_fb.clone();
        if let Some(vfb) = vk_framebuffer_of(&current_fb) {
            vfb.invalidate(&[ATTACHMENT_DEPTH_STENCIL]);
        }
        self.disable_scissor();
    }

    /// The border's variant: its colour-management features and transfer
    /// functions, from the conversion of the default (SDR) description into
    /// the work buffer, the direction of the uniforms
    /// (`cm_uniforms_work_buffer`).
    ///
    /// HyperWM (docs/PICTURE.md, "Decoration colours"): upstream picks the
    /// features from the reverse conversion (work buffer into the default
    /// description), which is never SDR to HDR, so borders on an HDR output
    /// never got the SDR brightness and saturation that SDR windows get.
    fn get_deco_variant(&self, ctx: &RenderContext) -> ShaderVariant {
        let renderer = G_RENDERER.pin();
        let pmonitor = ctx.data.borrow().monitor.lock();
        let wb = renderer.work_buffer_image_description(ctx);
        let is_icc = wb.pin().value().icc.present;
        let settings = renderer.get_cm_settings(
            ctx,
            get_default_image_description(),
            wb,
            Sp::null(),
            true,
            pmonitor.sdr_min_luminance.get(),
            pmonitor.sdr_max_luminance.get(),
            false,
        );

        let mut features = SH_FEAT_ROUNDING | SH_FEAT_CM | global_features(ctx);
        if is_icc {
            features |= SH_FEAT_ICC;
        } else {
            if settings.needs_tonemap {
                features |= SH_FEAT_TONEMAP;
                if settings.tonemap_mode == 3 {
                    features |= SH_FEAT_ALT_TONEMAP;
                }
            }
            if settings.needs_sdr_mod {
                features |= SH_FEAT_SDR_MOD;
            }
        }
        ShaderVariant {
            features,
            source_tf: settings.source_tf,
            target_tf: settings.target_tf,
        }
    }

    /// The colour-management block of a shadow's or an inner glow's gradient
    /// colour drawn into a framebuffer of description `target`: the
    /// conversion of the default (SDR) description into `target` with the
    /// monitor's SDR range, brightness and saturation (the settings SDR
    /// windows get), without an ICC profile (the decorations have no ICC
    /// variant). With colour management off it is an identity conversion
    /// (the inner glow reads the block in every variant).
    ///
    /// HyperWM (docs/PICTURE.md, "Decoration colours"): upstream draws the
    /// encoded colour into linear (FP16) work buffers, a grey haze on HDR
    /// outputs.
    fn decoration_cm_uniforms(
        &self,
        ctx: &RenderContext,
        target: &PImageDescription,
    ) -> hyperwm_vulkan::cm::CmUniforms {
        if !self.decoration_cm_enabled() {
            return identity_cm_uniforms();
        }
        let pmonitor = ctx.data.borrow().monitor.lock();
        let settings = G_RENDERER.pin().get_cm_settings(
            ctx,
            get_default_image_description(),
            target.clone(),
            Sp::null(),
            true,
            pmonitor.sdr_min_luminance.get(),
            pmonitor.sdr_max_luminance.get(),
            false,
        );
        hyperwm_vulkan::cm::CmUniforms::from_settings(&vk_cm_settings(&settings))
    }

    /// Whether the decorations convert their colours (colour management is
    /// supported and `render:cm_enabled` is on, as `get_shader_variant` keeps
    /// the colour-managed variants).
    fn decoration_cm_enabled(&self) -> bool {
        self.cm_supported.get() && config_int("render:cm_enabled") != 0
    }

    /// The gradient uniforms: the colours, their count and the angle.
    fn gradient(grad: &GradientValueData) -> ([[f32; 4]; 10], i32, f32) {
        let mut out = [[0.0f32; 4]; 10];
        let count = (grad.colors_ok_lab_a.len() / 4).min(10);
        for (i, chunk) in grad
            .colors_ok_lab_a
            .as_chunks::<4>()
            .0
            .iter()
            .take(count)
            .enumerate()
        {
            out[i] = *chunk;
        }
        let angle = ((grad.angle as f64 / (std::f64::consts::PI / 180.0)) as i32 % 360) as f64
            * (std::f64::consts::PI / 180.0);
        // The length is that of the colours the block holds (`vec4 gradient[10]`): passing the full count would make
        // the shader read past the array (past the uniform block on Vulkan) for a gradient of more than ten colours.
        (out, count as i32, angle as f32)
    }

    pub fn render_border(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        grad: &GradientValueData,
        data: BorderRenderData,
    ) {
        self.render_border_impl(ctx, box_, grad, None, 0.0, data);
    }

    pub fn render_border_lerp(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        data: BorderRenderData,
    ) {
        self.render_border_impl(ctx, box_, grad1, Some(grad2), lerp, data);
    }

    // The two border drawing entry points differ only in the second gradient's uniforms; one body with an optional second gradient.
    fn render_border_impl(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        grad1: &GradientValueData,
        grad2: Option<&GradientValueData>,
        lerp: f32,
        data: BorderRenderData,
    ) {
        rassert!(
            box_.w > 0.0 && box_.h > 0.0,
            "Tried to render rect with width/height < 0!"
        );
        let pmonitor = ctx.data.borrow().monitor.clone();
        rassert!(pmonitor.valid(), "Tried to render rect without begin()!");
        let pmonitor = pmonitor.lock();

        if ctx.data.borrow().damage.empty() {
            return;
        }

        let mut inner_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut inner_box);

        if data.border_size < 1 {
            return;
        }

        let mut scaled_border_size =
            (data.border_size as f32 * pmonitor.scale.get()).round() as i32;
        scaled_border_size =
            (scaled_border_size as f32 * render_modif.combined_scale()).round() as i32;

        // adjust box
        let mut new_box = inner_box;
        new_box.x -= scaled_border_size as f64;
        new_box.y -= scaled_border_size as f64;
        new_box.w += 2.0 * scaled_border_size as f64;
        new_box.h += 2.0 * scaled_border_size as f64;

        let round = data.round as f32
            + if data.round == 0 {
                0.0
            } else {
                scaled_border_size as f32
            };

        let renderer = G_RENDERER.pin();
        let gl_matrix = renderer.project_box_to_target(ctx, &new_box, None);

        let blend = self.blend.get();
        self.blend(true);

        let skip_cm = !self.cm_supported.get()
            || !renderer
                .work_buffer_image_description(ctx)
                .pin()
                .needs_cm(&get_default_image_description());
        let (variant, cm) = if !skip_cm {
            let v = self.get_deco_variant(ctx);
            (
                v,
                Some(self.cm_uniforms_work_buffer(ctx, &get_default_image_description())),
            )
        } else {
            (
                ShaderVariant {
                    features: crate::render::shader_loader::SH_FEAT_ROUNDING | global_features(ctx),
                    ..Default::default()
                },
                None,
            )
        };
        let Some(shader) = self.get_shader_variant(FragShader::Border1, &variant) else {
            self.blend(blend);
            return;
        };

        let (g1, g1_len, angle1) = VulkanImpl::gradient(grad1);
        let (g2, g2_len, angle2) = grad2.map_or(([[0.0; 4]; 10], 0, 0.0), VulkanImpl::gradient);

        let top_left = new_box.pos();
        let full_size = new_box.size();
        let params = BorderParams {
            gradient: g1,
            gradient2: if grad2.is_some_and(|g| !g.colors_ok_lab_a.is_empty()) {
                g2
            } else {
                [[0.0; 4]; 10]
            },
            full_size_untransformed: [new_box.w as f32, new_box.h as f32],
            top_left: [top_left.x as f32, top_left.y as f32],
            full_size: [full_size.x as f32, full_size.y as f32],
            radius_outer: if data.outer_round == -1 {
                round
            } else {
                data.outer_round as f32
            },
            radius: round,
            rounding_power: data.rounding_power,
            thick: scaled_border_size as f32,
            angle: angle1,
            angle2: if grad2.is_some() { angle2 } else { 0.0 },
            gradient_lerp: if grad2.is_some() { lerp } else { 0.0 },
            alpha: data.a,
            gradient_length: g1_len,
            gradient2_length: if grad2.is_some() { g2_len } else { 0 },
        };

        let mirror = variant.features & SH_FEAT_MIRROR != 0;
        let prepared = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror,
            params: params.as_bytes(),
            textures: [None, None, None, None],
            sampler: SamplerState::default(),
            cm,
            push: tex_push(&gl_matrix, [0.0; 4], FULL_UV),
            mesh: None,
            blend: None,
        });

        // calculate the border's region, which we need to render over. No need to run the shader on
        // things outside there
        let mut border_region = ctx.data.borrow().damage.copy();
        border_region.intersect(&Region::from_box(&new_box));
        let mut inner = inner_box;
        inner.expand(-(scaled_border_size as f64) - round as f64);
        border_region.subtract(&Region::from_box(&inner));

        let clip_box = ctx.data.borrow().clip_box;
        if clip_box.w != 0.0 && clip_box.h != 0.0 {
            border_region.intersect(&Region::from_box(&clip_box));
        }

        if let Some(prepared) = prepared
            && !border_region.empty()
        {
            self.draw_region(ctx, &border_region, &prepared);
        }

        self.blend(blend);
    }

    pub fn render_rounded_shadow(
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
        self.render_rounded_shadow_lerp(
            ctx,
            box_,
            round,
            rounding_power,
            range,
            color,
            &GradientValueData::default(),
            0.0,
            a,
            presentation,
        );
    }

    pub fn render_rounded_shadow_lerp(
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
        let pmonitor = ctx.data.borrow().monitor.clone();
        rassert!(pmonitor.valid(), "Tried to render shadow without begin()!");
        rassert!(
            box_.w > 0.0 && box_.h > 0.0,
            "Tried to render shadow with width/height < 0!"
        );
        let pmonitor = pmonitor.lock();

        if ctx.data.borrow().damage.empty() {
            return;
        }

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        let pshadowpower = config_int("decoration:shadow:render_power");

        let shadowpower = (pshadowpower as i32).clamp(1, 4);

        let renderer = G_RENDERER.pin();
        let gl_matrix = renderer.project_box_to_target(ctx, &new_box, None);

        self.blend(true);

        let current_fb = ctx.data.borrow().current_fb.clone();
        // A framebuffer without an image description draws as the default description.
        let description = current_fb.image_description();
        let description = if description.valid() {
            description
        } else {
            get_default_image_description()
        };
        // HyperWM (docs/PICTURE.md, "Decoration colours"): with colour
        // management the shadow always takes the colour-managed variant, which
        // converts the gradient's colour into the framebuffer, a linear (FP16)
        // one included; upstream takes it only for framebuffers that are not
        // linear, and only to premultiply.
        let needs_cm = self.decoration_cm_enabled();
        let cm_uniforms = needs_cm.then(|| self.decoration_cm_uniforms(ctx, &description));
        let features = (if needs_cm { SH_FEAT_CM } else { 0 }) | global_features(ctx);
        let Some(shader) = self.get_shader_variant(
            FragShader::Shadow,
            &ShaderVariant {
                features,
                source_tf: get_default_image_description()
                    .pin()
                    .value()
                    .transfer_function,
                target_tf: description.pin().value().transfer_function,
            },
        ) else {
            return;
        };

        let color = grad1.colors.first().cloned().unwrap_or_default();

        let converted = renderer.get_converted_color(ctx, &color.strip_a());

        let (g1, g1_len, angle1) = VulkanImpl::gradient(grad1);
        let (g2, g2_len, angle2) = VulkanImpl::gradient(grad2);

        let top_left = Vector2D::new((range + round) as f64, (range + round) as f64);
        let bottom_right = Vector2D::new(
            new_box.w - (range + round) as f64,
            new_box.h - (range + round) as f64,
        );
        let full_size = Vector2D::new(new_box.w, new_box.h);

        let mut params = ShadowParams {
            gradient: g1,
            gradient2: if grad2.colors_ok_lab_a.is_empty() {
                [[0.0; 4]; 10]
            } else {
                g2
            },
            color_srgb: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
            // Rounded corners
            top_left: [top_left.x as f32, top_left.y as f32],
            bottom_right: [bottom_right.x as f32, bottom_right.y as f32],
            window_top_left: [-1.0, -1.0],
            window_bottom_right: [-1.0, -1.0],
            full_size: [full_size.x as f32, full_size.y as f32],
            radius: round as f32,
            rounding_power,
            range: range as f32,
            shadow_power: shadowpower as f32,
            thick: 0.0,
            angle: angle1,
            angle2,
            gradient_lerp: lerp,
            alpha: a,
            gradient_length: g1_len,
            gradient2_length: g2_len,
            _pad0: [0.0; 3],
        };

        let clip_box = ctx.data.borrow().clip_box;
        let mut draw_region = if clip_box.w != 0.0 && clip_box.h != 0.0 {
            let mut r = Region::from_rect(clip_box.x, clip_box.y, clip_box.w, clip_box.h);
            r.intersect(&ctx.data.borrow().damage);
            r
        } else {
            ctx.data.borrow().damage.clone()
        };

        let current_window = ctx.data.borrow().current_window.clone();
        if let Some(pwindow) = current_window.try_pin()
            && let Some(windowbox) =
                crate::desktop::view::view::IView::surface_logical_box(&*pwindow)
        {
            let mut scaled_window_box = windowbox;

            scaled_window_box
                .translate(&(presentation.workspace_offset + presentation.floating_offset));
            scaled_window_box.translate(&(-pmonitor.position.get()));
            scaled_window_box.scale(pmonitor.scale.get() as f64).round();
            render_modif.apply_to_box(&mut scaled_window_box);

            let cutout_top_left = scaled_window_box.pos() - new_box.pos();
            let cutout_bottom_right = cutout_top_left + scaled_window_box.size();

            let mut cutout_radius =
                0.0f32.max(pwindow.presentation().rounding() * pmonitor.scale.get());
            cutout_radius = (cutout_radius * render_modif.combined_scale()).round();

            params.window_top_left = [cutout_top_left.x as f32, cutout_top_left.y as f32];
            params.window_bottom_right =
                [cutout_bottom_right.x as f32, cutout_bottom_right.y as f32];
            params.thick = cutout_radius;

            let mut cut = scaled_window_box;
            cut.expand(-(cutout_radius.round() as f64));
            draw_region.subtract(&Region::from_box(&cut));
        }

        let cm = cm_uniforms.map(|u| (u, None));
        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror: features & SH_FEAT_MIRROR != 0,
            params: params.as_bytes(),
            textures: [None, None, None, None],
            sampler: SamplerState::default(),
            cm,
            push: tex_push(
                &gl_matrix,
                [
                    converted.r as f32,
                    converted.g as f32,
                    converted.b as f32,
                    color.a as f32,
                ],
                FULL_UV,
            ),
            mesh: None,
            blend: None,
        }) else {
            return;
        };

        if !draw_region.empty() {
            self.draw_region(ctx, &draw_region, &prepared);
        }
    }

    pub fn render_inner_glow(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        color: &GradientValueData,
        glow_power: i32,
        a: f32,
    ) {
        self.render_inner_glow_lerp(
            ctx,
            box_,
            round,
            rounding_power,
            range,
            color,
            &GradientValueData::default(),
            0.0,
            glow_power,
            a,
        );
    }

    pub fn render_inner_glow_lerp(
        &self,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        glow_power: i32,
        a: f32,
    ) {
        let _ = glow_power; // unused: the option decides
        rassert!(
            ctx.data.borrow().monitor.valid(),
            "Tried to render inner glow without begin()!"
        );
        rassert!(
            box_.w > 0.0 && box_.h > 0.0,
            "Tried to render inner glow with width/height < 0!"
        );

        if ctx.data.borrow().damage.empty() {
            return;
        }

        let mut new_box = *box_;
        let render_modif = ctx.data.borrow().render_modif.clone();
        render_modif.apply_to_box(&mut new_box);

        let pglowpower = config_int("decoration:glow:render_power");

        let glowpower = (pglowpower as i32).clamp(1, 4);

        let renderer = G_RENDERER.pin();
        let gl_matrix = renderer.project_box_to_target(ctx, &new_box, None);

        self.blend(true);

        let features = global_features(ctx);
        let Some(shader) = self.get_shader_variant(
            FragShader::InnerGlow,
            &ShaderVariant {
                features,
                ..Default::default()
            },
        ) else {
            return;
        };

        let color = grad1.colors.first().cloned().unwrap_or_default();

        let converted = renderer.get_converted_color(ctx, &color.strip_a());

        let (g1, g1_len, angle1) = VulkanImpl::gradient(grad1);
        let (g2, g2_len, angle2) = VulkanImpl::gradient(grad2);

        let top_left = Vector2D::new(round as f64, round as f64);
        let bottom_right = Vector2D::new(new_box.w - round as f64, new_box.h - round as f64);
        let full_size = Vector2D::new(new_box.w, new_box.h);

        let params = GlowParams {
            gradient: g1,
            gradient2: if grad2.colors_ok_lab_a.is_empty() {
                [[0.0; 4]; 10]
            } else {
                g2
            },
            color_srgb: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32 * a,
            ],
            top_left: [top_left.x as f32, top_left.y as f32],
            bottom_right: [bottom_right.x as f32, bottom_right.y as f32],
            full_size: [full_size.x as f32, full_size.y as f32],
            radius: round as f32,
            rounding_power,
            range: range as f32,
            shadow_power: glowpower as f32,
            angle: angle1,
            angle2,
            gradient_lerp: lerp,
            alpha: a,
            gradient_length: g1_len,
            gradient2_length: g2_len,
        };

        // HyperWM (docs/PICTURE.md, "Decoration colours"): the glow's module
        // reads the colour-management block in every variant and converts the
        // gradient's colour into the framebuffer with it.
        let current_fb = ctx.data.borrow().current_fb.clone();
        let description = current_fb.image_description();
        let description = if description.valid() {
            description
        } else {
            get_default_image_description()
        };
        let cm_uniforms = self.decoration_cm_uniforms(ctx, &description);

        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror: features & SH_FEAT_MIRROR != 0,
            params: params.as_bytes(),
            textures: [None, None, None, None],
            sampler: SamplerState::default(),
            cm: Some((cm_uniforms, None)),
            push: tex_push(
                &gl_matrix,
                [
                    converted.r as f32,
                    converted.g as f32,
                    converted.b as f32,
                    color.a as f32 * a,
                ],
                FULL_UV,
            ),
            mesh: None,
            blend: None,
        }) else {
            return;
        };

        let clip_box = ctx.data.borrow().clip_box;
        if clip_box.w != 0.0 && clip_box.h != 0.0 {
            let mut damage_clip = Region::from_rect(clip_box.x, clip_box.y, clip_box.w, clip_box.h);
            damage_clip.intersect(&ctx.data.borrow().damage);

            if !damage_clip.empty() {
                self.draw_region(ctx, &damage_clip, &prepared);
            }
        } else {
            let damage = ctx.data.borrow().damage.clone();
            self.draw_region(ctx, &damage, &prepared);
        }
    }

    /// `draw_effect` (HyperWM; see the module notes): one fragment program
    /// over a box, once per damage rectangle, into the current framebuffer.
    pub fn draw_effect(&self, ctx: &RenderContext, draw: &EffectDraw<'_>, damage: &Region) {
        if damage.empty() {
            return;
        }
        let Some(shader) = self.get_shader_variant(draw.shader, &draw.variant) else {
            return;
        };
        let gl_matrix = G_RENDERER
            .pin()
            .project_box_to_target(ctx, &draw.box_, None);
        let mut textures: [Option<Rc<ImageRes>>; 4] = [None, None, None, None];
        for (i, t) in draw.textures.iter().enumerate() {
            textures[i] = texture_res(t);
        }
        let cm = draw.cm.as_ref().map(|cm| {
            let vk_settings = vk_cm_settings(&cm.settings);
            let lut = texture_res(&cm.icc_lut);
            if lut.is_some() {
                let size = cm.icc_lut.texture_base().size.get().x;
                let n = (size.cbrt()).round() as f32;
                (
                    hyperwm_vulkan::cm::CmUniforms::from_settings_icc(&vk_settings, n),
                    lut,
                )
            } else {
                (
                    hyperwm_vulkan::cm::CmUniforms::from_settings(&vk_settings),
                    None,
                )
            }
        });
        let Some(prepared) = self.prepare_draw(&DrawInput {
            shader,
            vertex: VertexKind::Quad,
            mirror: draw.variant.features & SH_FEAT_MIRROR != 0,
            params: draw.params,
            textures,
            sampler: draw.sampler,
            cm,
            push: tex_push(&gl_matrix, draw.color, draw.uv_rect.unwrap_or(FULL_UV)),
            mesh: None,
            blend: Some(draw.blend == BlendMode::Premultiplied),
        }) else {
            return;
        };
        self.draw_region(ctx, damage, &prepared);
        self.disable_scissor();
    }

    /// Clears the context's current framebuffer to `color` in `damage`
    /// (`glClearBufferfv` per rectangle; HyperWM).
    pub fn clear(&self, ctx: &RenderContext, color: &ColorRgba, damage: &Region) {
        let value = vk::ClearColorValue {
            float32: [
                color.r as f32,
                color.g as f32,
                color.b as f32,
                color.a as f32,
            ],
        };
        if damage.empty() {
            self.disable_scissor();
            self.clear_color_attachment(0, value);
            return;
        }
        let transform = ctx.data.borrow().transform_damage;
        damage.for_each_rect(|rect| {
            self.scissor_pixman(ctx, Some(rect), transform);
            self.clear_color_attachment(0, value);
        });
        self.disable_scissor();
    }

    /// Clears an integer colour attachment of the current framebuffer
    /// (`glClearBufferuiv`, the fluid simulation's targets; HyperWM) in
    /// `damage`, the whole target when it is empty.
    pub fn clear_uint(&self, ctx: &RenderContext, value: [u32; 4], damage: &Region) {
        let value = vk::ClearColorValue { uint32: value };
        if damage.empty() {
            self.disable_scissor();
            self.clear_color_attachment(0, value);
            return;
        }
        let transform = ctx.data.borrow().transform_damage;
        damage.for_each_rect(|rect| {
            self.scissor_pixman(ctx, Some(rect), transform);
            self.clear_color_attachment(0, value);
        });
        self.disable_scissor();
    }

    /// The mirror framebuffer screen sharing reads.
    pub fn save_buffer_for_mirror(&self, ctx: &RenderContext, box_: &CBox) -> bool {
        let pmonitor = ctx.data.borrow().monitor.lock();
        let resources = pmonitor.resources().pin();
        let tex = if resources.mirror_tex.get().valid() {
            resources.mirror_tex.get()
        } else {
            ctx.data.borrow().current_fb.get_texture()
        };
        if !tex.valid() {
            log!(Err, "Invalid source texture for mirror");
            return false;
        }
        let fb = resources.mirror_fb();
        let renderer = G_RENDERER.pin();
        let _guard = renderer.bind_temp_fb(ctx, fb);

        log!(Trace, "CM: save_buffer_for_mirror");

        self.blend(false);

        let final_damage = ctx.data.borrow().final_damage.clone();
        self.render_texture(
            ctx,
            tex,
            box_,
            TextureRenderData {
                damage: Some(final_damage),
                a: 1.0,
                round: 0,
                discard_active: false,
                allow_custom_uv: false,
                ..Default::default()
            },
        );

        self.blend(true);

        true
    }

    /// The program of a variant, made on first use; `None` when its module is missing.
    pub fn get_shader_variant(
        &self,
        frag: FragShader,
        variant: &ShaderVariant,
    ) -> Option<Rc<Shader>> {
        let shaders = self.shaders.get()?;
        let pcm = config_int("render:cm_enabled");
        let normalized = variant.normalized(pcm != 0);
        let name = crate::render::shader_loader::module_name(frag, &normalized)?;
        if let Some(s) = shaders.frag_variants.borrow().get(&name) {
            return Some(s.clone());
        }

        log!(
            Info,
            "compiling feature set {} (TFs {} -> {}) for {}",
            normalized.features,
            normalized.source_tf as i32,
            normalized.target_tf as i32,
            name
        );

        let shader = match crate::render::shader_loader::spirv(&name) {
            Some(bytes) => {
                Shader::new(&self.context, &name, &hyperwm_vulkan::shaders::words(bytes))
            }
            None => Err(hyperwm_vulkan::Error::Unsupported(format!(
                "no module {name}"
            ))),
        };
        match shader {
            Ok(s) => {
                let s = Rc::new(s);
                shaders.frag_variants.borrow_mut().insert(name, s.clone());
                Some(s)
            }
            Err(e) => {
                log!(
                    Err,
                    "shader features {} failed for {}: {}",
                    normalized.features,
                    name,
                    e
                );
                None
            }
        }
    }

    pub fn destroy_monitor_resources(&self, monitor: MonitorWp) {
        let entry = {
            let mut fbs = self.monitor_bg_fbs.borrow_mut(); // leaf
            fbs.iter()
                .position(|(m, _)| *m == monitor)
                .map(|i| fbs.remove(i))
        };
        drop(entry);

        if let Some(m) = monitor.try_pin() {
            log!(
                Debug,
                "Monitor {} -> destroyed all render data",
                m.name.get()
            );
        }
    }

    pub fn render_off_to_main(&self, ctx: &RenderContext, off: Sp<dyn IFramebuffer>) {
        let ts = ctx.data.borrow().monitor.pin().transformed_size.get();
        let monbox = CBox::new(0.0, 0.0, ts.x, ts.y);
        self.render_texture_primitive(ctx, off.get_texture(), &monbox);
    }

    /// Sets the viewport.
    pub fn set_viewport(&self, x: i32, y: i32, width: i32, height: i32) {
        self.viewport.set((x, y, width, height));
    }

    /// Makes `fb` the target of the next draws (ends and begins dynamic rendering with the layout
    /// barriers its sampled images need).
    pub fn bind_framebuffer(&self, ctx: &RenderContext, fb: Sp<dyn IFramebuffer>) {
        let _ = ctx;
        if !fb.valid() {
            self.unbind_framebuffer();
            return;
        }
        fb.bind();
    }

    pub fn binding_guard(&self) -> FramebufferBindingGuard {
        FramebufferBindingGuard {
            bound: self.bound.get(),
            bound_target: self.bound_target.borrow().clone(),
            viewport: self.viewport.get(),
        }
    }

    pub fn get_drm_format_modifiers(&self, format: DrmFormatCode) -> Vec<u64> {
        self.drm_formats
            .iter()
            .find(|f| f.drm_format == format)
            .map(|f| f.modifiers.clone())
            .unwrap_or_default()
    }

    pub fn explicit_sync_supported(&self) -> bool {
        self.explicit_sync
    }

    pub fn fp16_supported(&self) -> bool {
        self.fp16_supported
    }

    /// Returns the drm formats.
    pub fn get_drm_formats(&self) -> Vec<DrmFormat> {
        self.drm_formats.clone()
    }

    /// Whether the device is a software rasterizer.
    pub fn is_software(&self) -> bool {
        self.context.info().device_type == vk::PhysicalDeviceType::CPU
    }
}

impl Drop for VulkanImpl {
    /// Releases the resources.
    fn drop(&mut self) {
        self.monitor_bg_fbs.get_mut().clear();
        self.finish();
        let listeners = std::mem::take(self.listeners.get_mut());
        drop(listeners);
        let screen = self.final_screen_shader.get_mut().take();
        drop(screen);
        let shaders = self.shaders.get_mut().take();
        drop(shaders);
        let device = self.context.device();
        let frames = std::mem::take(self.frames.get_mut());
        for slot in frames {
            // SAFETY: every slot finished (finish above).
            unsafe { device.destroy_fence(slot.fence, None) };
            self.pool.free(&[slot.cmd]);
        }
        // SAFETY: nothing uses the samplers and layouts any more.
        unsafe {
            for (_, s) in self.samplers.get_mut().drain() {
                device.destroy_sampler(s, None);
            }
            device.destroy_pipeline_layout(self.pipeline_layout, None);
            device.destroy_descriptor_set_layout(self.cm_set_layout, None);
            device.destroy_descriptor_set_layout(self.draw_set_layout, None);
        }
    }
}

/// The modifiers advertised for a format the device samples
/// with `supported` (`None` or empty: the device does not import it, and the
/// format is left out). With `HYPERWM_RENDER_NO_MODIFIERS` only
/// `DRM_FORMAT_MOD_LINEAR` is advertised. Vulkan imports with explicit
/// modifiers only (there is no implicit modifier), so a format whose LINEAR layout the device cannot import is
/// left out instead of being advertised with a modifier no import accepts.
fn advertised_modifiers(supported: Option<Vec<u64>>, disable_mods: bool) -> Option<Vec<u64>> {
    let supported = supported.filter(|m| !m.is_empty())?;
    if !disable_mods {
        return Some(supported);
    }
    supported
        .contains(&hyperwm_drm::DRM_FORMAT_MOD_LINEAR)
        .then(|| vec![hyperwm_drm::DRM_FORMAT_MOD_LINEAR])
}

/// Whether two image descriptions have the same value.
fn same_description(a: &PImageDescription, b: &PImageDescription) -> bool {
    match (a.try_pin(), b.try_pin()) {
        (Some(a), Some(b)) => a.value() == b.value(),
        (None, None) => true,
        _ => false,
    }
}

/// The [`VkFramebuffer`] behind an `IFramebuffer` (`GLFB(fb)`).
pub(crate) fn vk_framebuffer_of(fb: &Sp<dyn IFramebuffer>) -> Option<Sp<VkFramebuffer>> {
    if !fb.valid() {
        return None;
    }
    let v = hyperwm_utils::memory::dynamic_pointer_cast::<VkFramebuffer, _>(fb);
    v.valid().then_some(v)
}

/// Exchanges the first and third channels of `width` x `height` texels of
/// four equal channels (`bytes_per_pixel` 4 or 8) in rows of `stride` bytes:
/// the read-back of formats whose DRM channel order has no Vulkan format.
fn swap_red_blue(
    out: &mut [u8],
    bytes_per_pixel: usize,
    width: usize,
    height: usize,
    stride: usize,
) {
    let channel = bytes_per_pixel / 4;
    if channel == 0 || !bytes_per_pixel.is_multiple_of(4) {
        return;
    }
    for y in 0..height {
        for x in 0..width {
            let p = y * stride + x * bytes_per_pixel;
            if p + bytes_per_pixel > out.len() {
                return;
            }
            for c in 0..channel {
                out.swap(p + c, p + 2 * channel + c);
            }
        }
    }
}

/// The sync_file of everything submitted so far.
pub struct VkSync {
    base: SyncFdManagerBase,
}

impl Object for VkSync {}
hyperwm_utils::impl_castable!(VkSync: dyn ISyncFdManager);

impl VkSync {
    /// Null when the device exports no sync_files or the submission failed.
    pub fn create() -> hyperwm_utils::memory::Up<VkSync> {
        let vkimpl = G_VULKAN.pin();
        rassert!(
            vkimpl.explicit_sync_supported(),
            "Tried to create an EGL sync when syncs are not supported on the gpu"
        );

        let Some(fd) = vkimpl.create_sync_file() else {
            log!(Err, "sync_file export failed");
            return hyperwm_utils::memory::Up::null();
        };

        let sync = VkSync {
            base: SyncFdManagerBase::default(),
        };
        sync.base.fd.set(FileDescriptor::from(fd));
        sync.base.valid.set(true);
        hyperwm_utils::memory::make_unique(sync)
    }
}

impl ISyncFdManager for VkSync {
    fn sync_fd_manager_base(&self) -> &SyncFdManagerBase {
        &self.base
    }
}

global!(
    /// The Vulkan backend, created at startup with the renderer (unit render-core sets both;
    /// docs/PICTURE.md).
    pub static G_VULKAN: VulkanImpl
);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_blur_uv_divides_by_the_texture() {
        let uv = resolve_blur_uv(
            &CBox::new(10.0, 20.0, 50.0, 40.0),
            &Vector2D::new(100.0, 200.0),
        );
        assert_eq!((uv.x, uv.y, uv.w, uv.h), (0.1, 0.1, 0.5, 0.2));
        assert_eq!(
            resolve_blur_uv(&CBox::new(1.0, 1.0, 1.0, 1.0), &Vector2D::new(0.0, 5.0)),
            CBox::default()
        );
    }

    #[test]
    fn tex_push_transposes_the_row_major_matrix() {
        let m = Mat3x3::from_array([1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0]);
        let p = tex_push(&m, [0.5; 4], FULL_UV);
        assert_eq!(p.proj[0], [1.0, 4.0, 7.0, 0.0]);
        assert_eq!(p.proj[1], [2.0, 5.0, 8.0, 0.0]);
        assert_eq!(p.proj[2], [3.0, 6.0, 9.0, 0.0]);
    }

    #[test]
    fn sampler_state_maps_wrap_and_filter() {
        let s = SamplerState {
            nearest: true,
            wrap_x: WRAP_REPEAT,
            wrap_y: WRAP_CLAMP_TO_EDGE,
        }
        .desc(1);
        assert_eq!(s.filter, vk::Filter::NEAREST);
        assert_eq!(s.address_u, vk::SamplerAddressMode::REPEAT);
        assert_eq!(s.address_v, vk::SamplerAddressMode::CLAMP_TO_EDGE);
        let s = SamplerState::default().desc(4);
        assert_eq!(s.mipmap_mode, vk::SamplerMipmapMode::LINEAR);
        assert_eq!(s.max_lod, 3);
    }

    #[test]
    fn gradient_angles_wrap_whole_degrees() {
        let g = GradientValueData {
            colors: Vec::new(),
            colors_ok_lab_a: vec![0.1, 0.2, 0.3, 1.0, 0.4, 0.5, 0.6, 1.0],
            // 370 degrees: wraps to 10.
            angle: (370.0f64.to_radians()) as f32,
        };
        let (out, len, angle) = VulkanImpl::gradient(&g);
        assert_eq!(len, 2);
        assert_eq!(out[1], [0.4, 0.5, 0.6, 1.0]);
        assert!((angle - 10.0f32.to_radians()).abs() < 1e-5);
    }

    #[test]
    fn advertised_modifiers_need_a_format_the_device_imports() {
        use hyperwm_drm::DRM_FORMAT_MOD_LINEAR as LINEAR;
        const TILED: u64 = 0x0100_0000_0000_0001; // I915_FORMAT_MOD_X_TILED
        // The device's modifiers as they are.
        assert_eq!(
            advertised_modifiers(Some(vec![TILED, LINEAR]), false),
            Some(vec![TILED, LINEAR])
        );
        // A format the device does not import is left out, with or without
        // HYPERWM_RENDER_NO_MODIFIERS.
        assert_eq!(advertised_modifiers(None, false), None);
        assert_eq!(advertised_modifiers(Some(Vec::new()), false), None);
        assert_eq!(advertised_modifiers(None, true), None);
        assert_eq!(advertised_modifiers(Some(Vec::new()), true), None);
        // HYPERWM_RENDER_NO_MODIFIERS: LINEAR only, where the device imports it.
        assert_eq!(
            advertised_modifiers(Some(vec![TILED, LINEAR]), true),
            Some(vec![LINEAR])
        );
        assert_eq!(advertised_modifiers(Some(vec![TILED]), true), None);
    }

    #[test]
    fn gradient_length_stays_within_the_block() {
        // Twelve colours: the block holds ten (`vec4 gradient[10]`), so the
        // shader is told ten and reads none past the array.
        let colors_ok_lab_a: Vec<f32> = (0..12).flat_map(|i| [i as f32, 0.0, 0.0, 1.0]).collect();
        let g = GradientValueData {
            colors: Vec::new(),
            colors_ok_lab_a,
            angle: 0.0,
        };
        let (out, len, _) = VulkanImpl::gradient(&g);
        assert_eq!(len, 10);
        assert_eq!(out[9], [9.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn swap_red_blue_exchanges_channels() {
        let mut px = [1u8, 2, 3, 4, 5, 6, 7, 8];
        swap_red_blue(&mut px, 4, 2, 1, 8);
        assert_eq!(px, [3, 2, 1, 4, 7, 6, 5, 8]);
        let mut px16 = [1u8, 1, 2, 2, 3, 3, 4, 4];
        swap_red_blue(&mut px16, 8, 1, 1, 8);
        assert_eq!(px16, [3, 3, 2, 2, 1, 1, 4, 4]);
    }
}
