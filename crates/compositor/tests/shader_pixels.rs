// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit shaders; docs/PICTURE.md section 7): the renderer's
// shader modules (crates/compositor/shaders/spv, built from the GLSL under shaders/glsl) drawn on Mesa's lavapipe into small
// RGBA16F targets and read back. `harness = false`: `main` selects lavapipe before any Vulkan instance exists
// (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe every case prints `skipped:` and passes.
//
// The harness is the pipeline layout of docs/PICTURE.md section 4.2 (set 0: CmUniforms, the ICC LUT and its
// sampler; set 1: the draw's block, four textures, the main and the auxiliary sampler; 80 bytes of push constants
// for both stages) with tex.vert's triangle strip, as the element renderer builds it.
//
// Expected values are derived from the shader sources (the formulas are restated in Rust below, each
// citing its file) and from first principles written next to the assertions, never from running the shader under
// test; the tests check the programs where a mistake would show: the parameter blocks' meaning, the texture and
// sampler bindings, the vertex shader's orientation, discards and the premultiplied colour handling.

use std::sync::OnceLock;

use hyperwm_compositor::render::shader_loader::{
    TEX_MESH_VERTEX_MODULE, TEX_VERTEX_MODULE, all_modules, spirv,
};
use hyperwm_compositor::render::vk::shader_layouts::{
    self as layouts, Blur1Params, Blur2Params, BlurFinishParams, BlurPrepareParams, BorderParams,
    GlitchParams, GlowParams, QuadParams, ShadowParams, Std140Block, SurfaceParams, TexPush,
};
use hyperwm_vulkan::cm::{
    self, CmParams, CmSettings, CmUniforms, IccLut, TfRange, TonemapParams, TransferFunction,
    color_primaries,
};
use hyperwm_vulkan::image::ImageOptions;
use hyperwm_vulkan::testing::{isolate_caches, lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Buffer, Context, ContextOptions, Image, ImageDesc, command, shaders, vk};

// ---------------------------------------------------------------------------------------------------------------
// Half floats (RGBA16F targets and textures).

fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32 - 127 + 15;
    let mantissa = bits & 0x007f_ffff;
    if exponent >= 31 {
        return sign | 0x7c00;
    }
    if exponent <= 0 {
        if exponent < -10 {
            return sign;
        }
        let m = (mantissa | 0x0080_0000) >> (1 - exponent);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    // Round to nearest (ties up), which is as good as the tests need. The rounding carry may run out of the
    // mantissa into the exponent (a value just below a power of two), which is why this adds rather than ORs.
    let rounded = ((exponent as u32) << 10) + ((mantissa + 0x1000) >> 13);
    sign | rounded as u16
}

fn f16_to_f32(half: u16) -> f32 {
    let sign = if half & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((half >> 10) & 0x1f);
    let mantissa = f32::from(half & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        31 => {
            if mantissa == 0.0 {
                sign * f32::INFINITY
            } else {
                f32::NAN
            }
        }
        e => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The harness.

type Pixel = [f32; 4];

fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            let options = ContextOptions {
                application_name: "hyperwm-compositor shader pixels".into(),
                allow_software: true,
                ..Default::default()
            };
            Some(Context::new(&options).expect("a lavapipe context"))
        })
        .clone()
}

const FLOAT_FORMAT: vk::Format = vk::Format::R16G16B16A16_SFLOAT;
const UINT_FORMAT: vk::Format = vk::Format::R16G16B16A16_UINT;

/// A sampled image.
struct Tex {
    image: Image,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    Nearest,
    Linear,
}

/// Where the vertices of a draw come from.
enum Vertices<'a> {
    /// tex.vert: the unit square's strip.
    Quad,
    /// tex_mesh.vert: a triangle list of (x, y, u, v).
    Mesh(&'a [[f32; 4]]),
}

/// One draw into a fresh target.
struct Run<'a> {
    frag: &'a str,
    vertices: Vertices<'a>,
    params: Vec<u8>,
    cm: Option<CmUniforms>,
    /// The ICC profile's 3D LUT (set 0 binding 1) of the `_cm_icc` modules.
    lut: Option<&'a Tex>,
    textures: [Option<&'a Tex>; 4],
    main: Filter,
    push: TexPush,
    attachments: u32,
    format: vk::Format,
    size: (u32, u32),
    clear: Pixel,
    blend: bool,
}

/// The push constants of a quad that covers the target: the output projection times the project box of a box
/// (x, y, w, h) on a target of `size` (a mat3 acting on column vectors, uploaded column-major; the third column
/// keeps z = 1 as the affine matrices do).
fn projection(size: (u32, u32), x: f32, y: f32, w: f32, h: f32) -> [[f32; 4]; 3] {
    let (tw, th) = (size.0 as f32, size.1 as f32);
    [
        [2.0 * w / tw, 0.0, 0.0, 0.0],
        [0.0, 2.0 * h / th, 0.0, 0.0],
        [2.0 * x / tw - 1.0, 2.0 * y / th - 1.0, 1.0, 0.0],
    ]
}

impl<'a> Run<'a> {
    fn new(frag: &'a str, size: (u32, u32)) -> Run<'a> {
        Run {
            frag,
            vertices: Vertices::Quad,
            params: Vec::new(),
            cm: None,
            lut: None,
            textures: [None; 4],
            main: Filter::Nearest,
            push: TexPush {
                proj: projection(size, 0.0, 0.0, size.0 as f32, size.1 as f32),
                color: [0.0; 4],
                uv_rect: [0.0, 0.0, 1.0, 1.0],
            },
            attachments: 1,
            format: FLOAT_FORMAT,
            size,
            clear: [0.0; 4],
            blend: false,
        }
    }

    fn params(mut self, block: &impl Std140Block) -> Run<'a> {
        self.params = block.as_bytes().to_vec();
        self
    }

    fn tex(mut self, slot: usize, texture: &'a Tex) -> Run<'a> {
        self.textures[slot] = Some(texture);
        self
    }
}

struct Gpu {
    ctx: Context,
    set0: vk::DescriptorSetLayout,
    set1: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    nearest: vk::Sampler,
    linear: vk::Sampler,
}

fn sampler(ctx: &Context, filter: vk::Filter) -> vk::Sampler {
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(filter)
        .min_filter(filter)
        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .max_lod(0.0);
    // SAFETY: valid creation info for this device.
    unsafe { ctx.device().create_sampler(&info, None).unwrap() }
}

fn binding(index: u32, ty: vk::DescriptorType) -> vk::DescriptorSetLayoutBinding<'static> {
    vk::DescriptorSetLayoutBinding::default()
        .binding(index)
        .descriptor_type(ty)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::ALL_GRAPHICS)
}

impl Gpu {
    fn new(ctx: Context) -> Gpu {
        let device = ctx.device();
        let ubo = vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC;
        let image = vk::DescriptorType::SAMPLED_IMAGE;
        let smp = vk::DescriptorType::SAMPLER;
        let set0_bindings = [
            binding(layouts::CM_UNIFORMS_BINDING, ubo),
            binding(layouts::CM_ICC_LUT_BINDING, image),
            binding(layouts::CM_ICC_SAMPLER_BINDING, smp),
        ];
        let set1_bindings = [
            binding(layouts::DRAW_PARAMS_BINDING, ubo),
            binding(layouts::DRAW_TEX0_BINDING, image),
            binding(layouts::DRAW_TEX1_BINDING, image),
            binding(layouts::DRAW_TEX2_BINDING, image),
            binding(layouts::DRAW_TEX3_BINDING, image),
            binding(layouts::DRAW_SAMPLER_BINDING, smp),
            binding(layouts::DRAW_AUX_SAMPLER_BINDING, smp),
        ];
        // SAFETY: valid creation infos; the objects live as long as the device (the context is never dropped:
        // it is kept by a static).
        unsafe {
            let set0 = device
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&set0_bindings),
                    None,
                )
                .unwrap();
            let set1 = device
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&set1_bindings),
                    None,
                )
                .unwrap();
            let set_layouts = [set0, set1];
            let push = [vk::PushConstantRange {
                stage_flags: vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                offset: 0,
                size: std::mem::size_of::<TexPush>() as u32,
            }];
            let layout = device
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default()
                        .set_layouts(&set_layouts)
                        .push_constant_ranges(&push),
                    None,
                )
                .unwrap();
            let nearest = sampler(&ctx, vk::Filter::NEAREST);
            let linear = sampler(&ctx, vk::Filter::LINEAR);
            Gpu {
                set0,
                set1,
                layout,
                nearest,
                linear,
                ctx,
            }
        }
    }

    /// An image with `bytes` as its contents (tightly packed rows).
    fn texture(&self, format: vk::Format, width: u32, height: u32, bytes: &[u8]) -> Tex {
        let ctx = &self.ctx;
        let desc = ImageDesc::new(
            width,
            height,
            format,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        );
        let image = Image::new(ctx, &desc).expect("a sampled image");
        let staging = Buffer::new(
            ctx,
            bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            true,
        )
        .unwrap();
        staging.write(0, bytes);
        let device = ctx.device();
        command::one_shot(ctx, |cmd| {
            transition(
                ctx,
                cmd,
                image.raw,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            );
            let region = vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                })
                .image_extent(vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                });
            // SAFETY: the staging buffer holds the pixels; the image is in TRANSFER_DST_OPTIMAL.
            unsafe {
                device.cmd_copy_buffer_to_image(
                    cmd,
                    staging.raw,
                    image.raw,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                );
            }
            transition(
                ctx,
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
        })
        .unwrap();
        Tex { image }
    }

    fn texture_f16(&self, width: u32, height: u32, texels: &[Pixel]) -> Tex {
        assert_eq!(texels.len(), (width * height) as usize);
        let bytes: Vec<u8> = texels
            .iter()
            .flatten()
            .flat_map(|v| f32_to_f16(*v).to_le_bytes())
            .collect();
        self.texture(FLOAT_FORMAT, width, height, &bytes)
    }

    /// A 3D RGBA16F image, `size` texels on each side, x varying fastest.
    fn lut(&self, size: u32, texels: &[Pixel]) -> Tex {
        assert_eq!(texels.len(), (size * size * size) as usize);
        let bytes: Vec<u8> = texels
            .iter()
            .flatten()
            .flat_map(|v| f32_to_f16(*v).to_le_bytes())
            .collect();
        let ctx = &self.ctx;
        let desc = ImageDesc::new(
            size,
            size,
            FLOAT_FORMAT,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
        );
        let options = ImageOptions {
            depth: size,
            ..ImageOptions::default()
        };
        let image = Image::new_with(ctx, &desc, &options).expect("a 3D image");
        let staging = Buffer::new(
            ctx,
            bytes.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            true,
        )
        .unwrap();
        staging.write(0, &bytes);
        let device = ctx.device();
        command::one_shot(ctx, |cmd| {
            transition(
                ctx,
                cmd,
                image.raw,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            );
            let region = vk::BufferImageCopy::default()
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                })
                .image_extent(vk::Extent3D {
                    width: size,
                    height: size,
                    depth: size,
                });
            // SAFETY: the staging buffer holds the texels; the image is in TRANSFER_DST_OPTIMAL.
            unsafe {
                device.cmd_copy_buffer_to_image(
                    cmd,
                    staging.raw,
                    image.raw,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                );
            }
            transition(
                ctx,
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
        })
        .unwrap();
        Tex { image }
    }

    fn texture_u16(&self, width: u32, height: u32, texels: &[[u16; 4]]) -> Tex {
        assert_eq!(texels.len(), (width * height) as usize);
        let bytes: Vec<u8> = texels
            .iter()
            .flatten()
            .flat_map(|v| v.to_le_bytes())
            .collect();
        self.texture(UINT_FORMAT, width, height, &bytes)
    }

    fn pipeline(&self, run: &Run<'_>) -> vk::Pipeline {
        let ctx = &self.ctx;
        let device = ctx.device();
        let (vert_name, mesh) = match run.vertices {
            Vertices::Quad => (TEX_VERTEX_MODULE, false),
            Vertices::Mesh(_) => (TEX_MESH_VERTEX_MODULE, true),
        };
        let module = |name: &str| {
            let bytes = spirv(name).unwrap_or_else(|| panic!("{name} is not embedded"));
            shaders::create_module(ctx, &shaders::words(bytes)).expect("a shader module")
        };
        let vert = module(vert_name);
        let frag = module(run.frag);
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(vert)
                .name(c"main"),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(frag)
                .name(c"main"),
        ];
        let bindings = [vk::VertexInputBindingDescription {
            binding: 0,
            stride: 16,
            input_rate: vk::VertexInputRate::VERTEX,
        }];
        let attributes = [
            vk::VertexInputAttributeDescription {
                location: 0,
                binding: 0,
                format: vk::Format::R32G32_SFLOAT,
                offset: 0,
            },
            vk::VertexInputAttributeDescription {
                location: 1,
                binding: 0,
                format: vk::Format::R32G32_SFLOAT,
                offset: 8,
            },
        ];
        let vertex_input = if mesh {
            vk::PipelineVertexInputStateCreateInfo::default()
                .vertex_binding_descriptions(&bindings)
                .vertex_attribute_descriptions(&attributes)
        } else {
            vk::PipelineVertexInputStateCreateInfo::default()
        };
        let assembly = vk::PipelineInputAssemblyStateCreateInfo::default().topology(if mesh {
            vk::PrimitiveTopology::TRIANGLE_LIST
        } else {
            vk::PrimitiveTopology::TRIANGLE_STRIP
        });
        let viewport = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let raster = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let attachment = if run.blend {
            vk::PipelineColorBlendAttachmentState::default()
                .blend_enable(true)
                .src_color_blend_factor(vk::BlendFactor::ONE)
                .dst_color_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                .color_blend_op(vk::BlendOp::ADD)
                .src_alpha_blend_factor(vk::BlendFactor::ONE)
                .dst_alpha_blend_factor(vk::BlendFactor::ONE_MINUS_SRC_ALPHA)
                .alpha_blend_op(vk::BlendOp::ADD)
                .color_write_mask(vk::ColorComponentFlags::RGBA)
        } else {
            vk::PipelineColorBlendAttachmentState::default()
                .color_write_mask(vk::ColorComponentFlags::RGBA)
        };
        let blend_attachments = vec![attachment; run.attachments as usize];
        let blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = vec![run.format; run.attachments as usize];
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&assembly)
            .viewport_state(&viewport)
            .rasterization_state(&raster)
            .multisample_state(&multisample)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.layout)
            .push_next(&mut rendering);
        // SAFETY: valid creation info; the modules are destroyed once the pipeline exists.
        unsafe {
            let pipeline = device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
                .map_err(|(_, e)| e)
                .unwrap_or_else(|e| panic!("{}: {e}", run.frag))[0];
            device.destroy_shader_module(vert, None);
            device.destroy_shader_module(frag, None);
            pipeline
        }
    }

    /// Draws `run` and reads every attachment back (row-major).
    fn render(&self, run: &Run<'_>) -> Vec<Vec<Pixel>> {
        let ctx = &self.ctx;
        let device = ctx.device();
        let (width, height) = run.size;
        let pipeline = self.pipeline(run);
        let ubo_usage = vk::BufferUsageFlags::UNIFORM_BUFFER;
        let cm_ubo = Buffer::new(ctx, CmUniforms::SIZE as u64, ubo_usage, true).unwrap();
        cm_ubo.write(0, &run.cm.unwrap_or_default().as_bytes());
        let params_size = run.params.len().max(16);
        let params_ubo = Buffer::new(ctx, params_size as u64, ubo_usage, true).unwrap();
        params_ubo.write(0, &run.params);

        let dummy = self.texture_f16(1, 1, &[[0.0; 4]]);
        let targets: Vec<Image> = (0..run.attachments)
            .map(|_| {
                let desc = ImageDesc::new(
                    width,
                    height,
                    run.format,
                    vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::TRANSFER_SRC,
                );
                Image::new(ctx, &desc).expect("a render target")
            })
            .collect();
        let pixel_bytes = 8usize;
        let readbacks: Vec<Buffer> = targets
            .iter()
            .map(|_| {
                Buffer::new(
                    ctx,
                    (width as usize * height as usize * pixel_bytes) as u64,
                    vk::BufferUsageFlags::TRANSFER_DST,
                    true,
                )
                .unwrap()
            })
            .collect();
        let mesh_buffer = match &run.vertices {
            Vertices::Mesh(vertices) => {
                let bytes: Vec<u8> = vertices
                    .iter()
                    .flatten()
                    .flat_map(|v| v.to_ne_bytes())
                    .collect();
                let buffer = Buffer::new(
                    ctx,
                    bytes.len() as u64,
                    vk::BufferUsageFlags::VERTEX_BUFFER,
                    true,
                )
                .unwrap();
                buffer.write(0, &bytes);
                Some((buffer, vertices.len() as u32))
            }
            Vertices::Quad => None,
        };

        // SAFETY: valid creation infos; everything is destroyed after the work finished (one_shot waits).
        unsafe {
            let sizes = [
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC,
                    descriptor_count: 2,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::SAMPLED_IMAGE,
                    descriptor_count: 5,
                },
                vk::DescriptorPoolSize {
                    ty: vk::DescriptorType::SAMPLER,
                    descriptor_count: 4,
                },
            ];
            let pool = device
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(2)
                        .pool_sizes(&sizes),
                    None,
                )
                .unwrap();
            let set_layouts = [self.set0, self.set1];
            let sets = device
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&set_layouts),
                )
                .unwrap();
            let cm_info = [vk::DescriptorBufferInfo {
                buffer: cm_ubo.raw,
                offset: 0,
                range: CmUniforms::SIZE as u64,
            }];
            let params_info = [vk::DescriptorBufferInfo {
                buffer: params_ubo.raw,
                offset: 0,
                range: params_size as u64,
            }];
            let main_sampler = match run.main {
                Filter::Nearest => self.nearest,
                Filter::Linear => self.linear,
            };
            let image_infos: Vec<[vk::DescriptorImageInfo; 1]> = run
                .textures
                .iter()
                .map(|t| {
                    [vk::DescriptorImageInfo {
                        sampler: vk::Sampler::null(),
                        image_view: t.unwrap_or(&dummy).image.view,
                        image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    }]
                })
                .collect();
            let sampler_infos = [
                [vk::DescriptorImageInfo {
                    sampler: main_sampler,
                    image_view: vk::ImageView::null(),
                    image_layout: vk::ImageLayout::UNDEFINED,
                }],
                [vk::DescriptorImageInfo {
                    sampler: self.linear,
                    image_view: vk::ImageView::null(),
                    image_layout: vk::ImageLayout::UNDEFINED,
                }],
            ];
            let lut_info = [vk::DescriptorImageInfo {
                sampler: vk::Sampler::null(),
                image_view: run.lut.unwrap_or(&dummy).image.view,
                image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            }];
            let lut_sampler_info = [vk::DescriptorImageInfo {
                sampler: self.linear,
                image_view: vk::ImageView::null(),
                image_layout: vk::ImageLayout::UNDEFINED,
            }];
            let mut writes = vec![
                vk::WriteDescriptorSet::default()
                    .dst_set(sets[0])
                    .dst_binding(layouts::CM_ICC_LUT_BINDING)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .image_info(&lut_info),
                vk::WriteDescriptorSet::default()
                    .dst_set(sets[0])
                    .dst_binding(layouts::CM_ICC_SAMPLER_BINDING)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .image_info(&lut_sampler_info),
                vk::WriteDescriptorSet::default()
                    .dst_set(sets[0])
                    .dst_binding(layouts::CM_UNIFORMS_BINDING)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                    .buffer_info(&cm_info),
                vk::WriteDescriptorSet::default()
                    .dst_set(sets[1])
                    .dst_binding(layouts::DRAW_PARAMS_BINDING)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER_DYNAMIC)
                    .buffer_info(&params_info),
                vk::WriteDescriptorSet::default()
                    .dst_set(sets[1])
                    .dst_binding(layouts::DRAW_SAMPLER_BINDING)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .image_info(&sampler_infos[0]),
                vk::WriteDescriptorSet::default()
                    .dst_set(sets[1])
                    .dst_binding(layouts::DRAW_AUX_SAMPLER_BINDING)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .image_info(&sampler_infos[1]),
            ];
            for (slot, info) in image_infos.iter().enumerate() {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(sets[1])
                        .dst_binding(layouts::DRAW_TEX0_BINDING + slot as u32)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(info),
                );
            }
            device.update_descriptor_sets(&writes, &[]);

            command::one_shot(ctx, |cmd| {
                let mut attachments = Vec::new();
                for target in &targets {
                    transition(
                        ctx,
                        cmd,
                        target.raw,
                        vk::ImageLayout::UNDEFINED,
                        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                    );
                    let clear = if run.format == UINT_FORMAT {
                        vk::ClearValue {
                            color: vk::ClearColorValue {
                                uint32: [
                                    run.clear[0] as u32,
                                    run.clear[1] as u32,
                                    run.clear[2] as u32,
                                    run.clear[3] as u32,
                                ],
                            },
                        }
                    } else {
                        vk::ClearValue {
                            color: vk::ClearColorValue { float32: run.clear },
                        }
                    };
                    attachments.push(
                        vk::RenderingAttachmentInfo::default()
                            .image_view(target.view)
                            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .load_op(vk::AttachmentLoadOp::CLEAR)
                            .store_op(vk::AttachmentStoreOp::STORE)
                            .clear_value(clear),
                    );
                }
                let rendering = vk::RenderingInfo::default()
                    .render_area(vk::Rect2D {
                        offset: vk::Offset2D::default(),
                        extent: vk::Extent2D { width, height },
                    })
                    .layer_count(1)
                    .color_attachments(&attachments);
                device.cmd_begin_rendering(cmd, &rendering);
                device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
                device.cmd_bind_descriptor_sets(
                    cmd,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.layout,
                    0,
                    &sets,
                    &[0, 0],
                );
                device.cmd_push_constants(
                    cmd,
                    self.layout,
                    vk::ShaderStageFlags::VERTEX | vk::ShaderStageFlags::FRAGMENT,
                    0,
                    run.push.as_bytes(),
                );
                device.cmd_set_viewport(
                    cmd,
                    0,
                    &[vk::Viewport {
                        x: 0.0,
                        y: 0.0,
                        width: width as f32,
                        height: height as f32,
                        min_depth: 0.0,
                        max_depth: 1.0,
                    }],
                );
                device.cmd_set_scissor(
                    cmd,
                    0,
                    &[vk::Rect2D {
                        offset: vk::Offset2D::default(),
                        extent: vk::Extent2D { width, height },
                    }],
                );
                match &mesh_buffer {
                    Some((buffer, count)) => {
                        device.cmd_bind_vertex_buffers(cmd, 0, &[buffer.raw], &[0]);
                        device.cmd_draw(cmd, *count, 1, 0, 0);
                    }
                    None => device.cmd_draw(cmd, 4, 1, 0, 0),
                }
                device.cmd_end_rendering(cmd);
                for (target, readback) in targets.iter().zip(&readbacks) {
                    transition(
                        ctx,
                        cmd,
                        target.raw,
                        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    );
                    let region = vk::BufferImageCopy::default()
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: 1,
                        })
                        .image_extent(vk::Extent3D {
                            width,
                            height,
                            depth: 1,
                        });
                    device.cmd_copy_image_to_buffer(
                        cmd,
                        target.raw,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        readback.raw,
                        &[region],
                    );
                }
            })
            .unwrap();
            device.destroy_descriptor_pool(pool, None);
            device.destroy_pipeline(pipeline, None);
        }

        readbacks
            .iter()
            .map(|buffer| {
                let mut bytes = vec![0u8; width as usize * height as usize * pixel_bytes];
                buffer.read(0, &mut bytes);
                bytes
                    .as_chunks::<8>()
                    .0
                    .iter()
                    .map(|texel| {
                        let channel =
                            |i: usize| u16::from_le_bytes([texel[2 * i], texel[2 * i + 1]]);
                        if run.format == UINT_FORMAT {
                            [0, 1, 2, 3].map(|i| f32::from(channel(i)))
                        } else {
                            [0, 1, 2, 3].map(|i| f16_to_f32(channel(i)))
                        }
                    })
                    .collect()
            })
            .collect()
    }
}

/// A full barrier between layouts (the tests are not about synchronisation).
fn transition(
    ctx: &Context,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    old: vk::ImageLayout,
    new: vk::ImageLayout,
) {
    let barrier = vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
        .old_layout(old)
        .new_layout(new)
        .image(image)
        .subresource_range(vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        });
    let barriers = [barrier];
    let dependency = vk::DependencyInfo::default().image_memory_barriers(&barriers);
    // SAFETY: `cmd` is recording and `image` is a live colour image.
    unsafe { ctx.device().cmd_pipeline_barrier2(cmd, &dependency) };
}

fn gpu() -> Option<Gpu> {
    Some(Gpu::new(context()?))
}

// ---------------------------------------------------------------------------------------------------------------
// Comparisons and the formulas restated from the shader sources.

fn assert_pixel(got: Pixel, want: Pixel, what: &str) {
    for c in 0..4 {
        let tolerance = 2e-3 + 2e-3 * want[c].abs();
        assert!(
            (got[c] - want[c]).abs() <= tolerance,
            "{what}: channel {c}: got {got:?}, want {want:?}"
        );
    }
}

fn assert_image(got: &[Pixel], want: &[Pixel], what: &str) {
    assert_eq!(got.len(), want.len(), "{what}: pixel count");
    for (i, (g, w)) in got.iter().zip(want).enumerate() {
        assert_pixel(*g, *w, &format!("{what}, pixel {i}"));
    }
}

fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// src/render/shaders/glsl/rounding.glsl's `SMOOTHING_CONSTANT`.
const SMOOTHING: f32 = std::f32::consts::PI / 5.346_658;

/// rounding.glsl's `rounding` for the pixel with centre `frag`: `None` where it discards, else the factor it
/// multiplies the colour with.
fn ref_rounding(
    frag: [f32; 2],
    radius: f32,
    power: f32,
    top_left: [f32; 2],
    full: [f32; 2],
) -> Option<f32> {
    let mut p = [
        frag[0] - (top_left[0] + full[0] * 0.5),
        frag[1] - (top_left[1] + full[1] * 0.5),
    ];
    p = p.map(f32::abs);
    p = [
        p[0] - (full[0] * 0.5 - radius),
        p[1] - (full[1] * 0.5 - radius),
    ];
    p = [p[0] + 1.0 / full[0], p[1] + 1.0 / full[1]];
    if p[0] + p[1] > radius {
        let dist = (p[0].powf(power) + p[1].powf(power)).powf(1.0 / power);
        if dist > radius + SMOOTHING {
            return None;
        }
        return Some(1.0 - smoothstep(0.0, 1.0, (dist - radius + SMOOTHING) / (SMOOTHING * 2.0)));
    }
    Some(1.0)
}

/// The centre of the pixel at column `x`, row `y`.
fn centre(x: u32, y: u32) -> [f32; 2] {
    [x as f32 + 0.5, y as f32 + 0.5]
}

fn pixels(width: u32, height: u32) -> impl Iterator<Item = (u32, u32)> {
    (0..height).flat_map(move |y| (0..width).map(move |x| (x, y)))
}

/// A texture whose texel (x, y) is distinct: premultiplied, alpha 1 unless noted.
fn ramp(width: u32, height: u32) -> Vec<Pixel> {
    pixels(width, height)
        .map(|(x, y)| {
            [
                (x as f32 + 1.0) / (width as f32 + 1.0),
                (y as f32 + 1.0) / (height as f32 + 1.0),
                ((x + y) as f32 + 1.0) / ((width + height) as f32 + 1.0),
                1.0,
            ]
        })
        .collect()
}

const CLEAR: Pixel = [0.0, 0.0, 0.0, 0.0];

// ---------------------------------------------------------------------------------------------------------------
// The cases.

/// Every fragment module builds a pipeline on lavapipe, which compiles its SPIR-V: the layout of docs/PICTURE.md
/// section 4.2 fits all of them, the mirror modules have their second attachment, the integer passes write
/// unsigned integers.
fn every_module_builds_a_pipeline() {
    let Some(gpu) = gpu() else { return };
    let mut count = 0;
    for name in all_modules().into_iter().filter(|n| n.ends_with(".frag")) {
        let mut run = Run::new(&name, (4, 4));
        if name.ends_with("_mirror.frag") {
            run.attachments = 2;
        }
        if matches!(
            name.as_str(),
            "blur/fluidjargraph.frag"
                | "blur/fluidjartrack.frag"
                | "blur/fluidjartrackingresample.frag"
        ) {
            run.format = UINT_FORMAT;
        }
        let pipeline = gpu.pipeline(&run);
        // SAFETY: the pipeline is unused.
        unsafe { gpu.ctx.device().destroy_pipeline(pipeline, None) };
        count += 1;
    }
    assert_eq!(count, 79, "79 fragment modules");
    // The mesh vertex shader with its vertex buffer, and the strip one.
    let mut run = Run::new("passthru.frag", (4, 4));
    run.vertices = Vertices::Mesh(&[]);
    let pipeline = gpu.pipeline(&run);
    // SAFETY: the pipeline is unused.
    unsafe { gpu.ctx.device().destroy_pipeline(pipeline, None) };
}

/// passthru.frag through tex.vert: the texture lands upright (texel (x, y) at column x, row y), whole.
fn passthru_draws_the_texture_upright() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(4, 4);
    let texture = gpu.texture_f16(4, 4, &texels);
    let run = Run::new("passthru.frag", (4, 4)).tex(0, &texture);
    let out = gpu.render(&run);
    // Pixel centre (x + 0.5) / 4 is texel x's centre: with nearest sampling every pixel shows its own texel.
    assert_image(&out[0], &texels, "passthru");
}

/// tex.vert's custom UV rectangle `TexPush.uvRect` = (u0, v0, u1, v1): the square's u runs from u0 to u1.
fn the_uv_rectangle_selects_part_of_the_texture() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(4, 4);
    let texture = gpu.texture_f16(4, 4, &texels);
    let mut run = Run::new("passthru.frag", (4, 4)).tex(0, &texture);
    run.push.uv_rect = [0.5, 0.0, 1.0, 1.0];
    let out = gpu.render(&run);
    // Column x samples u = 0.5 + 0.5 * (x + 0.5) / 4 = 0.5625, 0.6875, 0.8125, 0.9375: texels 2, 2, 3, 3 (u * 4).
    let want: Vec<Pixel> = pixels(4, 4)
        .map(|(x, y)| texels[(y * 4 + [2, 2, 3, 3][x as usize]) as usize])
        .collect();
    assert_image(&out[0], &want, "uv rectangle");
}

/// The box's position and size reach the screen: a 2 x 2 box at (1, 1) of a 4 x 4 target.
fn the_projection_places_the_box() {
    let Some(gpu) = gpu() else { return };
    let mut run = Run::new("quad.frag", (4, 4)).params(&QuadParams::default());
    run.push.proj = projection((4, 4), 1.0, 1.0, 2.0, 2.0);
    run.push.color = [0.25, 0.5, 0.75, 1.0];
    let out = gpu.render(&run);
    let want: Vec<Pixel> = pixels(4, 4)
        .map(|(x, y)| {
            if (1..3).contains(&x) && (1..3).contains(&y) {
                [0.25, 0.5, 0.75, 1.0]
            } else {
                CLEAR
            }
        })
        .collect();
    assert_image(&out[0], &want, "box at (1, 1)");
}

/// tex_mesh.vert: a triangle list with its own UVs (here the unit square's two triangles, u mirrored).
fn the_mesh_shader_draws_its_own_uvs() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(4, 4);
    let texture = gpu.texture_f16(4, 4, &texels);
    // (x, y, u, v), the corners (0, 0), (0, 1), (1, 0), (1, 0), (0, 1), (1, 1); u = 1 - x.
    let vertices = [
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 1.0, 1.0, 1.0],
        [1.0, 0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 1.0, 1.0],
        [1.0, 1.0, 0.0, 1.0],
    ];
    let mut run = Run::new("passthru.frag", (4, 4)).tex(0, &texture);
    run.vertices = Vertices::Mesh(&vertices);
    let out = gpu.render(&run);
    let want: Vec<Pixel> = pixels(4, 4)
        .map(|(x, y)| texels[(y * 4 + (3 - x)) as usize])
        .collect();
    assert_image(&out[0], &want, "mesh with mirrored u");
}

/// quad.frag: the push constant colour fills the box; QUAD_ROUNDING cuts the corners as rounding.glsl does.
fn quad_fills_and_rounds() {
    let Some(gpu) = gpu() else { return };
    let colour = [0.25, 0.5, 0.75, 1.0];
    let mut plain = Run::new("quad.frag", (8, 8)).params(&QuadParams::default());
    plain.push.color = colour;
    assert_image(&gpu.render(&plain)[0], &vec![colour; 64], "quad");

    let rounded_params = QuadParams {
        top_left: [0.0, 0.0],
        full_size: [8.0, 8.0],
        radius: 4.0,
        rounding_power: 2.0,
        flags: layouts::QUAD_ROUNDING,
        ..Default::default()
    };
    let mut rounded = Run::new("quad.frag", (8, 8)).params(&rounded_params);
    rounded.push.color = colour;
    let out = gpu.render(&rounded);
    let want: Vec<Pixel> = pixels(8, 8)
        .map(
            |(x, y)| match ref_rounding(centre(x, y), 4.0, 2.0, [0.0, 0.0], [8.0, 8.0]) {
                None => CLEAR,
                Some(k) => colour.map(|c| c * k),
            },
        )
        .collect();
    assert_image(&out[0], &want, "rounded quad");
    // By hand (rounding.glsl): the corner pixel (0, 0), centre (0.5, 0.5), folds to (3.5, 3.5) from the middle;
    // with radius 4 = half the size the offset is (3.5, 3.5) + 1/8 each, whose length 5.13 is beyond
    // radius + SMOOTHING_CONSTANT = 4.59: discarded. The pixel (4, 4) is at (0.5, 0.5) + 1/8: inside, untouched.
    assert_pixel(out[0][0], CLEAR, "the corner is cut");
    assert_pixel(out[0][4 * 8 + 4], colour, "the middle is untouched");
}

/// quad_mirror.frag writes the sRGB colour to the second attachment, rounded alike.
fn quad_mirror_has_a_second_attachment() {
    let Some(gpu) = gpu() else { return };
    let params = QuadParams {
        color_srgb: [0.5, 0.25, 0.125, 0.5],
        ..Default::default()
    };
    let mut run = Run::new("quad_mirror.frag", (4, 4)).params(&params);
    run.attachments = 2;
    run.push.color = [1.0, 1.0, 1.0, 1.0];
    let out = gpu.render(&run);
    assert_image(&out[0], &vec![[1.0; 4]; 16], "main");
    assert_image(&out[1], &vec![[0.5, 0.25, 0.125, 0.5]; 16], "mirror");
}

/// rgbamatte.frag: the texture times the matte's red channel.
fn rgbamatte_masks_with_red() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(2, 2);
    let matte: Vec<Pixel> = [0.0, 0.25, 0.5, 1.0]
        .iter()
        .map(|m| [*m, 0.9, 0.9, 1.0])
        .collect();
    let texture = gpu.texture_f16(2, 2, &texels);
    let matte_texture = gpu.texture_f16(2, 2, &matte);
    let run = Run::new("rgbamatte.frag", (2, 2))
        .tex(0, &texture)
        .tex(1, &matte_texture);
    let want: Vec<Pixel> = texels
        .iter()
        .zip(&matte)
        .map(|(t, m)| t.map(|c| c * m[0]))
        .collect();
    assert_image(&gpu.render(&run)[0], &want, "matte");
}

fn surface_params() -> SurfaceParams {
    SurfaceParams {
        alpha: 1.0,
        flags: layouts::SURFACE_RGBA,
        uv_size: [1.0, 1.0],
        full_size: [4.0, 4.0],
        radius: 0.0,
        rounding_power: 2.0,
        ..Default::default()
    }
}

/// surface.frag without colour management: `pixColor *= alpha`, RGBX forcing alpha 1, the tint, the discards.
fn surface_scales_by_alpha_tints_and_discards() {
    let Some(gpu) = gpu() else { return };
    // Premultiplied texels with alphas 1, 0.5, 0.25 and 0.
    let texels: Vec<Pixel> = vec![
        [0.5, 0.25, 0.125, 1.0],
        [0.25, 0.125, 0.0625, 0.5],
        [0.125, 0.0625, 0.03125, 0.25],
        [0.0, 0.0, 0.0, 0.0],
    ];
    let texture = gpu.texture_f16(2, 2, &texels);
    let draw = |params: SurfaceParams| {
        let run = Run::new("surface/surface.frag", (2, 2))
            .params(&params)
            .tex(0, &texture);
        gpu.render(&run).remove(0)
    };

    // Plain: every channel times alpha.
    let alpha = SurfaceParams {
        alpha: 0.5,
        ..surface_params()
    };
    let want: Vec<Pixel> = texels.iter().map(|t| t.map(|c| c * 0.5)).collect();
    assert_image(&draw(alpha), &want, "alpha");

    // RGBX (no USE_RGBA): the colour with alpha 1, then alpha.
    let rgbx = SurfaceParams {
        flags: 0,
        alpha: 0.5,
        ..surface_params()
    };
    let want: Vec<Pixel> = texels
        .iter()
        .map(|t| [t[0] * 0.5, t[1] * 0.5, t[2] * 0.5, 0.5])
        .collect();
    assert_image(&draw(rgbx), &want, "rgbx");

    // The tint multiplies the colour only.
    let tint = SurfaceParams {
        flags: layouts::SURFACE_RGBA | layouts::SURFACE_TINT,
        tint: [0.5, 1.0, 0.25, 0.0],
        ..surface_params()
    };
    let want: Vec<Pixel> = texels
        .iter()
        .map(|t| [t[0] * 0.5, t[1], t[2] * 0.25, t[3]])
        .collect();
    assert_image(&draw(tint), &want, "tint");

    // discardOpaque: pixels with alpha * texel alpha == 1 are not drawn (the texel at (0, 0) only).
    let opaque = SurfaceParams {
        flags: layouts::SURFACE_RGBA | layouts::SURFACE_DISCARD_OPAQUE,
        ..surface_params()
    };
    let mut want = texels.clone();
    want[0] = CLEAR;
    assert_image(&draw(opaque), &want, "discard opaque");

    // discardAlpha with discardAlphaValue (tint.a) 0.25: texels with alpha <= 0.25 are not drawn.
    let low = SurfaceParams {
        flags: layouts::SURFACE_RGBA | layouts::SURFACE_DISCARD_ALPHA,
        tint: [0.0, 0.0, 0.0, 0.25],
        ..surface_params()
    };
    let mut want = texels.clone();
    want[2] = CLEAR;
    want[3] = CLEAR;
    assert_image(&draw(low), &want, "discard alpha");
}

/// surface.frag's rounding: the corner of a rounded window is cut and its edge softened.
fn surface_rounds_its_corners() {
    let Some(gpu) = gpu() else { return };
    let texels = vec![[0.5, 0.5, 0.5, 1.0]; 64];
    let texture = gpu.texture_f16(8, 8, &texels);
    let params = SurfaceParams {
        flags: layouts::SURFACE_RGBA | layouts::SURFACE_ROUNDING,
        top_left: [0.0, 0.0],
        full_size: [8.0, 8.0],
        radius: 3.0,
        rounding_power: 2.0,
        ..surface_params()
    };
    let run = Run::new("surface/surface.frag", (8, 8))
        .params(&params)
        .tex(0, &texture);
    let out = gpu.render(&run).remove(0);
    let want: Vec<Pixel> = pixels(8, 8)
        .map(
            |(x, y)| match ref_rounding(centre(x, y), 3.0, 2.0, [0.0, 0.0], [8.0, 8.0]) {
                None => CLEAR,
                Some(k) => [0.5 * k, 0.5 * k, 0.5 * k, k],
            },
        )
        .collect();
    assert_image(&out, &want, "rounded surface");
    assert_pixel(out[0], CLEAR, "the corner pixel is discarded");
}

/// The blur composition: `pixColor += blurredBG * ((1 - a) * mask * proportional)`, with the background UV
/// `v_texcoord * uvSize + uvOffset`.
fn surface_blends_the_blurred_background() {
    let Some(gpu) = gpu() else { return };
    let texels = vec![[0.25, 0.25, 0.25, 0.5]; 4];
    let texture = gpu.texture_f16(2, 2, &texels);
    // The background: a 2 x 1 texture, left half 0.4, right half 0.8 (all channels), read with uvSize 1 / offset 0.
    let background = gpu.texture_f16(2, 1, &[[0.4; 4], [0.8; 4]]);
    let matte = gpu.texture_f16(1, 1, &[[0.5, 0.0, 0.0, 1.0]]);
    let draw = |params: SurfaceParams, with_matte: bool| {
        let mut run = Run::new("surface/surface.frag", (2, 2))
            .params(&params)
            .tex(0, &texture)
            .tex(1, &background);
        if with_matte {
            run = run.tex(2, &matte);
        }
        gpu.render(&run).remove(0)
    };
    let blur = layouts::SURFACE_RGBA | layouts::SURFACE_BLUR;
    // Plain blur: window 0.25/0.5 (premultiplied); behind it the background times (1 - 0.5).
    let params = SurfaceParams {
        flags: blur,
        uv_offset: [0.0, 0.0],
        uv_size: [1.0, 1.0],
        blur_alpha: 1.0,
        ..surface_params()
    };
    let out = draw(params, false);
    // Column 0 reads the background at u = 0.25 (texel 0: 0.4), column 1 at u = 0.75 (texel 1: 0.8) through the
    // auxiliary (linear) sampler: 0.25 -> between the texel centres 0.25 and 0.75 -> exactly texel 0's value
    // (the sample is at the first centre); 0.75 -> the second centre.
    let want: Vec<Pixel> = pixels(2, 2)
        .map(|(x, _)| {
            let b = if x == 0 { 0.4 } else { 0.8 };
            [
                0.25 + b * 0.5,
                0.25 + b * 0.5,
                0.25 + b * 0.5,
                0.5 + b * 0.5,
            ]
        })
        .collect();
    assert_image(&out, &want, "blur");

    // BLUR_PROPORTIONAL: the background's weight is 1 - (1 - a)^3 = 0.875 at a = 0.5.
    let params = SurfaceParams {
        flags: blur | layouts::SURFACE_BLUR_PROPORTIONAL,
        ..params
    };
    let out = draw(params, false);
    let want: Vec<Pixel> = pixels(2, 2)
        .map(|(x, _)| {
            let b = if x == 0 { 0.4 } else { 0.8 };
            let k = 0.5 * 0.875;
            [0.25 + b * k, 0.25 + b * k, 0.25 + b * k, 0.5 + b * k]
        })
        .collect();
    assert_image(&out, &want, "proportional blur");

    // BLUR_MATTE: the weight is matte.r * blurAlpha = 0.5 * 0.8 (texture sampled at the matte's only texel).
    let params = SurfaceParams {
        flags: blur | layouts::SURFACE_BLUR_MATTE,
        blur_alpha: 0.8,
        ..params
    };
    let out = draw(params, true);
    let want: Vec<Pixel> = pixels(2, 2)
        .map(|(x, _)| {
            let b = if x == 0 { 0.4 } else { 0.8 };
            let k = 0.5 * 0.5 * 0.8;
            [0.25 + b * k, 0.25 + b * k, 0.25 + b * k, 0.5 + b * k]
        })
        .collect();
    assert_image(&out, &want, "matte blur");

    // The window is discarded where its alpha is 0 with BLUR_ALPHA_MASK (a transformed window's blur).
    let clear_texture = gpu.texture_f16(
        2,
        2,
        &[
            [0.0; 4],
            [0.25, 0.25, 0.25, 0.5],
            [0.0; 4],
            [0.25, 0.25, 0.25, 0.5],
        ],
    );
    let params = SurfaceParams {
        flags: blur | layouts::SURFACE_BLUR_ALPHA_MASK,
        blur_alpha: 1.0,
        ..params
    };
    let run = Run::new("surface/surface.frag", (2, 2))
        .params(&params)
        .tex(0, &clear_texture)
        .tex(1, &background);
    let out = gpu.render(&run).remove(0);
    assert_pixel(out[0], CLEAR, "alpha 0 is discarded under the alpha mask");
    assert_pixel(
        out[1],
        [
            0.25 + 0.8 * 0.5,
            0.25 + 0.8 * 0.5,
            0.25 + 0.8 * 0.5,
            0.5 + 0.8 * 0.5,
        ],
        "alpha 0.5 is blended",
    );
}

/// A colour-management module with the identity conversion and equal ranges returns the plain result, and reads
/// `sourceTF`/`targetTF` from CmUniforms.
fn surface_cm_reads_the_transfer_functions_from_the_block() {
    let Some(gpu) = gpu() else { return };
    // Straight colour 0.25 in both texels, with alphas 0.5 and 1.
    let texels = vec![[0.125, 0.125, 0.125, 0.5], [0.25, 0.25, 0.25, 1.0]];
    let texture = gpu.texture_f16(2, 1, &texels);
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let cm = |source: i32, target: i32, range: [f32; 2]| CmUniforms {
        src_tf_range: range,
        dst_tf_range: range,
        src_ref_luminance: 80.0,
        dst_ref_luminance: 80.0,
        max_luminance: 80.0,
        dst_max_luminance: 80.0,
        tonemap_mode: 0,
        sdr_saturation: 1.0,
        sdr_brightness_multiplier: 1.0,
        source_tf: source,
        target_tf: target,
        convert_matrix: identity,
        target_primaries_xyz: identity,
        ..Default::default()
    };
    let params = SurfaceParams {
        alpha: 0.5,
        ..surface_params()
    };
    let draw = |cm: CmUniforms| {
        let mut run = Run::new("surface/surface_cm.frag", (2, 1))
            .params(&params)
            .tex(0, &texture);
        run.cm = Some(cm);
        gpu.render(&run).remove(0)
    };
    // sRGB to sRGB with equal ranges: toNit and fromLinearNit cancel, the transfer functions cancel: the premultiplied
    // texel times alpha.
    let want: Vec<Pixel> = texels.iter().map(|t| t.map(|c| c * 0.5)).collect();
    assert_image(&draw(cm(9, 9, [0.2, 80.0])), &want, "srgb to srgb");

    // sRGB source and gamma 2.8 target (ranges 0..1): the straight channel 0.25 becomes ((0.25 + 0.055) / 1.055)^2.4 in
    // linear light (cm_helpers.glsl's tfInvSRGB: above the 0.04045 knee), then ^(1 / 2.8) (CM_TRANSFER_FUNCTION_GAMMA28).
    let linear = ((0.25f32 + 0.055) / 1.055).powf(2.4);
    let c = linear.powf(1.0 / 2.8);
    assert!(
        (c - 0.25).abs() > 0.05,
        "the transfer functions differ here: {c}"
    );
    let out = draw(cm(9, 3, [0.0, 1.0]));
    // The draw's alpha 0.5 multiplies the texel alphas 0.5 and 1.
    assert_pixel(
        out[0],
        [c * 0.25, c * 0.25, c * 0.25, 0.25],
        "srgb to gamma 2.8, alpha 0.25",
    );
    assert_pixel(
        out[1],
        [c * 0.5, c * 0.5, c * 0.5, 0.5],
        "srgb to gamma 2.8, alpha 0.5",
    );
}

fn border_params() -> BorderParams {
    let mut gradient = [[0.0; 4]; 10];
    // OkLabA (L, a, b, alpha) = (0.5, 0, 0, 1): grey. l = m = s = 0.5^3 = 0.125 linear, then fromLinearRGB with
    // the sRGB transfer function (gradient.glsl): srgb_encode(0.125).
    gradient[0] = [0.5, 0.0, 0.0, 1.0];
    BorderParams {
        gradient,
        full_size_untransformed: [16.0, 16.0],
        top_left: [0.0, 0.0],
        full_size: [16.0, 16.0],
        radius_outer: 0.0,
        radius: 0.0,
        rounding_power: 2.0,
        thick: 2.0,
        alpha: 1.0,
        gradient_length: 1,
        ..Default::default()
    }
}

/// A linear value encoded with the sRGB transfer function, as gradient.glsl encodes the gradient's colour (the
/// inverse of the sRGB decoding that made the OkLab stops of the configured colours).
fn srgb_encode(linear: f32) -> f32 {
    cm::from_linear_rgb([f64::from(linear); 3], TransferFunction::Srgb)[0] as f32
}

/// border.glsl's straight edges and corners: a border of `thick` pixels in the gradient's colour.
fn border_draws_a_ring() {
    let Some(gpu) = gpu() else { return };
    let grey = srgb_encode(0.125);
    let straight = Run::new("border/border.frag", (16, 16)).params(&border_params());
    let out = gpu.render(&straight).remove(0);
    // v_texcoord * 16 is the pixel's centre: a pixel is in the border when its distance to a side is <= 2:
    // columns and rows 0 and 1 (0.5, 1.5), and 14, 15.
    for (x, y) in pixels(16, 16) {
        let inside = (2..14).contains(&x) && (2..14).contains(&y);
        let want = if inside {
            CLEAR
        } else {
            [grey, grey, grey, 1.0]
        };
        assert_pixel(
            out[(y * 16 + x) as usize],
            want,
            &format!("border pixel ({x}, {y})"),
        );
    }

    // Rounded: radius = radiusOuter = 6 on a 16 x 16 box. The outer corner is cut, the ring follows the arc.
    let params = BorderParams {
        radius: 6.0,
        radius_outer: 6.0,
        ..border_params()
    };
    let run = Run::new("border/border.frag", (16, 16)).params(&params);
    let out = gpu.render(&run).remove(0);
    assert_pixel(out[0], CLEAR, "the outer corner is cut");
    assert_pixel(
        out[7],
        [grey, grey, grey, 1.0],
        "the top edge, away from the corners, is drawn",
    );
    assert_pixel(out[8 * 16 + 8], CLEAR, "the inside is not drawn");
    // On the arc: the pixel (2, 2) is 6 - sqrt(2) * 0.5.. from the corner circle's centre (6, 6) in pixel units:
    // its offset from the centre of the quarter circle is (3.5, 3.5) + 1/16 -> length 5.0: inside the radius 6
    // by 1.0; the ring is 2 wide (dist >= radius - thick/2... = 5): drawn with partial coverage.
    let pixel = out[2 * 16 + 2];
    assert!(pixel[3] > 0.0 && pixel[3] <= 1.0, "arc pixel {pixel:?}");

    // The mirror module writes the same colour to its second attachment.
    let mut run = Run::new("border/border_mirror.frag", (16, 16)).params(&border_params());
    run.attachments = 2;
    let out = gpu.render(&run);
    assert_image(&out[0], &out[1], "mirror equals the main colour");
    assert_pixel(out[1][0], [grey, grey, grey, 1.0], "mirror colour");

    // cm: identity conversion: sRGB source and target with equal ranges keep the colour.
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let mut run = Run::new("border/border_cm.frag", (16, 16)).params(&border_params());
    run.cm = Some(CmUniforms {
        src_tf_range: [0.2, 80.0],
        dst_tf_range: [0.2, 80.0],
        source_tf: 9,
        target_tf: 9,
        convert_matrix: identity,
        target_primaries_xyz: identity,
        ..Default::default()
    });
    let out = gpu.render(&run).remove(0);
    assert_pixel(
        out[0],
        [grey, grey, grey, 1.0],
        "border with colour management",
    );
    assert_pixel(
        out[8 * 16 + 8],
        CLEAR,
        "border with colour management: the inside",
    );
}

/// gradient.glsl: two colours along the angle, `getColorForCoord`'s linear interpolation.
fn border_gradient_runs_along_its_angle() {
    let Some(gpu) = gpu() else { return };
    let mut params = border_params();
    params.thick = 16.0; // the whole box is the border
    // Black to white (OkLab L 0 and 1): at angle 0 the progress is normalizedCoord.x (sine = 0), so the colour is
    // L = x, lin = x^3, encoded with the sRGB transfer function (gradient.glsl).
    params.gradient[0] = [0.0, 0.0, 0.0, 1.0];
    params.gradient[1] = [1.0, 0.0, 0.0, 1.0];
    params.gradient_length = 2;
    params.angle = 0.0;
    let run = Run::new("border/border.frag", (16, 16)).params(&params);
    let out = gpu.render(&run).remove(0);
    for x in [0u32, 5, 10, 15] {
        let u = (x as f32 + 0.5) / 16.0;
        let lin = u * u * u;
        let c = srgb_encode(lin);
        assert_pixel(
            out[8 * 16 + x as usize],
            [c, c, c, 1.0],
            &format!("gradient at column {x}"),
        );
    }
    // At a quarter turn (angle 1.5 < 1.57, sine ~ 1) the progress is y.
    params.angle = 1.5;
    let run = Run::new("border/border.frag", (16, 16)).params(&params);
    let out = gpu.render(&run).remove(0);
    let sine = 1.5f32.sin();
    for y in [0u32, 8, 15] {
        let v = (y as f32 + 0.5) / 16.0;
        let u = 0.5;
        let progress = v * sine + u * (1.0 - sine);
        let c = srgb_encode(progress * progress * progress);
        assert_pixel(
            out[y as usize * 16 + 8],
            [c, c, c, 1.0],
            &format!("gradient at row {y}"),
        );
    }
    // Two gradients mix by gradientLerp: 0.5 between white and black is L = 0.5 everywhere.
    let mut params = border_params();
    params.thick = 16.0;
    params.gradient[0] = [1.0, 0.0, 0.0, 1.0];
    params.gradient2[0] = [0.0, 0.0, 0.0, 1.0];
    params.gradient_length = 1;
    params.gradient2_length = 1;
    params.gradient_lerp = 0.5;
    let run = Run::new("border/border.frag", (16, 16)).params(&params);
    let out = gpu.render(&run).remove(0);
    let c = srgb_encode(0.125);
    assert_pixel(out[5 * 16 + 5], [c, c, c, 1.0], "gradient lerp");
}

/// shadow.glsl: the fall-off towards the box's edge, the corner arcs and the window's cut-out.
fn shadow_fades_out_and_leaves_the_window_free() {
    let Some(gpu) = gpu() else { return };
    let size = 32u32;
    let (range, power) = (8.0f32, 2.0f32);
    let params = ShadowParams {
        top_left: [range, range],
        bottom_right: [size as f32 - range, size as f32 - range],
        window_top_left: [range, range],
        window_bottom_right: [size as f32 - range, size as f32 - range],
        full_size: [size as f32, size as f32],
        radius: 0.0,
        rounding_power: 2.0,
        range,
        shadow_power: power,
        thick: 0.0,
        alpha: 1.0,
        gradient_length: 0,
        gradient2_length: 0,
        ..Default::default()
    };
    let mut run = Run::new("shadow.frag", (size, size)).params(&params);
    run.push.color = [0.5, 0.25, 1.0, 1.0];
    let out = gpu.render(&run).remove(0);
    // The window's rectangle (8, 8)-(24, 24) is cut out: its centre is not drawn.
    assert_pixel(out[16 * 32 + 16], CLEAR, "the window area is free");
    // Edge pixel (16, 2): the nearest side is 2.5 away (pixCoord = fullSize * v_texcoord = the pixel's centre):
    // alpha = (2.5 / 8)^2, the colour premultiplied by it.
    let a = (2.5f32 / range).powf(power);
    assert_pixel(out[2 * 32 + 16], [0.5 * a, 0.25 * a, a, a], "edge fall-off");
    // Corner pixel (6, 6): centre (6.5, 6.5), 1.5 left of and above the corner point (8, 8): length 2.1213; with
    // radius = range + 0 = 8 the arc is pixAlphaRoundedDistance(2.1213, 8, 8, 2) = ((8 - (2.1213 - 8 + 8)) / 8)^2.
    let d = (2.0f32 * 1.5 * 1.5).sqrt();
    let a = ((range - (d - 8.0 + range)) / range).powf(power);
    assert_pixel(out[6 * 32 + 6], [0.5 * a, 0.25 * a, a, a], "corner arc");
    // Beyond the arc (0, 0): the distance 11.3 is more than the radius 8: alpha 0, discarded.
    assert_pixel(out[0], CLEAR, "outside the corner arc");

    // The mirror module draws the sRGB colour with the shadow's alpha into the second attachment.
    let params = ShadowParams {
        color_srgb: [1.0, 0.5, 0.25, 1.0],
        ..params
    };
    let mut run = Run::new("shadow_mirror.frag", (size, size)).params(&params);
    run.attachments = 2;
    run.push.color = [0.5, 0.25, 1.0, 1.0];
    let out = gpu.render(&run);
    let a = (2.5f32 / range).powf(power);
    assert_pixel(
        out[1][2 * 32 + 16],
        [a, 0.5 * a, 0.25 * a, a],
        "mirror colour is premultiplied by the alpha",
    );
}

/// inner_glow.glsl: nothing in the middle, the colour towards the edges, the corner cut by the rounded rectangle.
fn inner_glow_hugs_the_edge() {
    let Some(gpu) = gpu() else { return };
    let params = GlowParams {
        top_left: [0.0, 0.0],
        bottom_right: [16.0, 16.0],
        full_size: [16.0, 16.0],
        radius: 4.0,
        rounding_power: 2.0,
        range: 4.0,
        shadow_power: 2.0,
        alpha: 1.0,
        ..Default::default()
    };
    let mut run = Run::new("inner_glow.frag", (16, 16)).params(&params);
    run.push.color = [1.0, 1.0, 1.0, 1.0];
    let out = gpu.render(&run).remove(0);
    // The middle is further than `range` from every edge: alpha 0, discarded.
    assert_pixel(out[8 * 16 + 8], CLEAR, "the middle has no glow");
    // The corner is outside the rounded rectangle (radius 4): sdf > 0, discarded.
    assert_pixel(out[0], CLEAR, "the corner is clipped");
    // Pixel (8, 0): the centre (8.5, 0.5) is 0.5 from the top, 15.5 from the bottom, 8.5 and 7.5 from the sides.
    // With k = range = 4 (innerGlowSmin): smin(0.5, 15.5) = 0.5 (|a - b| > k, h = 0); smin(8.5, 7.5) = 7.5 - 0.75^3
    // * 4 / 6 = 7.22; smin(0.5, 7.22) = 0.5 again. alpha = (1 - 0.5 / 4)^2 = 0.765625.
    let a = (1.0f32 - 0.5 / 4.0).powi(2);
    assert_pixel(out[8], [a, a, a, a], "the glow at the edge");
    // The mirror's second attachment takes the sRGB colour with that alpha.
    let params = GlowParams {
        color_srgb: [0.5, 0.5, 0.5, 1.0],
        ..params
    };
    let mut run = Run::new("inner_glow_mirror.frag", (16, 16)).params(&params);
    run.attachments = 2;
    run.push.color = [1.0, 1.0, 1.0, 1.0];
    let out = gpu.render(&run);
    assert_pixel(out[1][8], [0.5 * a, 0.5 * a, 0.5 * a, a], "glow mirror");
}

/// blurprepare.frag: contrast (the Schlick gain of gain.glsl) and brightness, nothing for alpha 0.
fn blur_prepare_applies_contrast_and_brightness() {
    let Some(gpu) = gpu() else { return };
    let texels = vec![
        [0.25, 0.75, 0.5, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        [0.5, 0.5, 0.5, 1.0],
        [0.25, 0.25, 0.25, 0.5],
    ];
    let texture = gpu.texture_f16(2, 2, &texels);
    let draw = |contrast: f32, brightness: f32| {
        let params = BlurPrepareParams {
            contrast,
            brightness,
            ..Default::default()
        };
        let run = Run::new("blur/blurprepare.frag", (2, 2))
            .params(&params)
            .tex(0, &texture);
        gpu.render(&run).remove(0)
    };
    // Neutral: the input.
    assert_image(&draw(1.0, 1.0), &texels, "neutral");
    // brightness * max(1, b): 2 doubles the colour (premultiplied), not the alpha; below 1 changes nothing.
    let want: Vec<Pixel> = texels
        .iter()
        .map(|t| [t[0] * 2.0, t[1] * 2.0, t[2] * 2.0, t[3]])
        .collect();
    assert_image(&draw(1.0, 2.0), &want, "brightness 2");
    assert_image(&draw(1.0, 0.5), &texels, "brightness 0.5 is ignored");
    // gain(x, k = 2): x < 0.5: 0.5 * (2x)^2, x >= 0.5: 1 - 0.5 * (2 (1 - x))^2 (gain.glsl). 0.25 -> 0.125;
    // 0.75 -> 0.875; 0.5 -> 0.5 (x >= 0.5: 1 - 0.5 * 1 = 0.5). The straight colour is divided out and the alpha put
    // back: the last texel (0.25 / 0.5 = 0.5, alpha 0.5) -> 0.5 * 0.5.
    let gain = |x: f32| {
        if x < 0.5 {
            0.5 * (2.0 * x).powi(2)
        } else {
            1.0 - 0.5 * (2.0 * (1.0 - x)).powi(2)
        }
    };
    let want = vec![
        [gain(0.25), gain(0.75), gain(0.5), 1.0],
        CLEAR,
        [0.5, 0.5, 0.5, 1.0],
        [gain(0.5) * 0.5, gain(0.5) * 0.5, gain(0.5) * 0.5, 0.5],
    ];
    assert_image(&draw(2.0, 1.0), &want, "contrast 2");
}

/// blur1.frag and blur2.frag: the dual Kawase taps and weights (blur1.glsl, blur2.glsl), against a CPU model of the
/// nearest-neighbour clamped texture.
fn blur_passes_sample_the_kawase_taps() {
    let Some(gpu) = gpu() else { return };
    let (sw, sh) = (5u32, 5u32);
    let source = ramp(sw, sh);
    let texture = gpu.texture_f16(sw, sh, &source);
    let fetch = |u: f32, v: f32| -> Pixel {
        let x = ((u * sw as f32).floor() as i32).clamp(0, sw as i32 - 1) as u32;
        let y = ((v * sh as f32).floor() as i32).clamp(0, sh as i32 - 1) as u32;
        source[(y * sw + x) as usize]
    };
    let add = |acc: &mut Pixel, p: Pixel, w: f32| {
        for c in 0..4 {
            acc[c] += p[c] * w;
        }
    };
    let (tw, th) = (4u32, 4u32);
    let (hx, hy, radius) = (0.1f32, 0.1f32, 1.0f32);

    // blur1: uv = v_texcoord * 2; 4 * centre + the four diagonal taps, over 8.
    let params = Blur1Params {
        halfpixel: [hx, hy],
        radius,
        passes: 1,
        vibrancy: 0.0,
        vibrancy_darkness: 0.0,
        ..Default::default()
    };
    let run = Run::new("blur/blur1.frag", (tw, th))
        .params(&params)
        .tex(0, &texture);
    let out = gpu.render(&run).remove(0);
    let want: Vec<Pixel> = pixels(tw, th)
        .map(|(x, y)| {
            let (u, v) = (
                (x as f32 + 0.5) / tw as f32 * 2.0,
                (y as f32 + 0.5) / th as f32 * 2.0,
            );
            let mut sum = [0.0; 4];
            add(&mut sum, fetch(u, v), 4.0);
            add(&mut sum, fetch(u - hx * radius, v - hy * radius), 1.0);
            add(&mut sum, fetch(u + hx * radius, v + hy * radius), 1.0);
            add(&mut sum, fetch(u + hx * radius, v - hy * radius), 1.0);
            add(&mut sum, fetch(u - hx * radius, v + hy * radius), 1.0);
            sum.map(|c| c / 8.0)
        })
        .collect();
    assert_image(&out, &want, "blur1");

    // blur2: uv = v_texcoord / 2; the eight taps at (-2h, 0), (-h, h) x2, (0, 2h), (h, h) x2, (2h, 0), (h, -h) x2,
    // (0, -2h), (-h, -h) x2, over 12.
    let params = Blur2Params {
        halfpixel: [hx, hy],
        radius,
        ..Default::default()
    };
    let run = Run::new("blur/blur2.frag", (tw, th))
        .params(&params)
        .tex(0, &texture);
    let out = gpu.render(&run).remove(0);
    let taps: [([f32; 2], f32); 8] = [
        ([-2.0 * hx, 0.0], 1.0),
        ([-hx, hy], 2.0),
        ([0.0, 2.0 * hy], 1.0),
        ([hx, hy], 2.0),
        ([2.0 * hx, 0.0], 1.0),
        ([hx, -hy], 2.0),
        ([0.0, -2.0 * hy], 1.0),
        ([-hx, -hy], 2.0),
    ];
    let want: Vec<Pixel> = pixels(tw, th)
        .map(|(x, y)| {
            let (u, v) = (
                (x as f32 + 0.5) / tw as f32 / 2.0,
                (y as f32 + 0.5) / th as f32 / 2.0,
            );
            let mut sum = [0.0; 4];
            for (offset, weight) in taps {
                add(
                    &mut sum,
                    fetch(u + offset[0] * radius, v + offset[1] * radius),
                    weight,
                );
            }
            sum.map(|c| c / 12.0)
        })
        .collect();
    assert_image(&out, &want, "blur2");

    // Both pass a constant image through unchanged (the weights sum to one), with the linear main sampler too.
    let flat = gpu.texture_f16(4, 4, &[[0.2, 0.4, 0.6, 0.8]; 16]);
    for (name, params) in [
        (
            "blur/blur1.frag",
            Blur1Params {
                halfpixel: [0.05, 0.05],
                radius: 2.0,
                passes: 1,
                ..Default::default()
            }
            .as_bytes()
            .to_vec(),
        ),
        (
            "blur/blur2.frag",
            Blur2Params {
                halfpixel: [0.05, 0.05],
                radius: 2.0,
                ..Default::default()
            }
            .as_bytes()
            .to_vec(),
        ),
    ] {
        let mut run = Run::new(name, (4, 4)).tex(0, &flat);
        run.params = params;
        run.main = Filter::Linear;
        let out = gpu.render(&run).remove(0);
        assert_image(&out, &vec![[0.2, 0.4, 0.6, 0.8]; 16], name);
    }
}

/// blurfinish.frag without colour management: brightness above 1 is ignored (`min(1, brightness)`), below 1 dims;
/// the noise stays within `noise * alpha / 2`.
fn blur_finish_dims_and_adds_bounded_noise() {
    let Some(gpu) = gpu() else { return };
    let texels = vec![[0.4, 0.2, 0.1, 0.8]; 16];
    let texture = gpu.texture_f16(4, 4, &texels);
    let draw = |noise: f32, brightness: f32| {
        let params = BlurFinishParams {
            noise,
            brightness,
            ..Default::default()
        };
        let run = Run::new("blur/blurfinish.frag", (4, 4))
            .params(&params)
            .tex(0, &texture);
        gpu.render(&run).remove(0)
    };
    assert_image(&draw(0.0, 1.0), &texels, "neutral");
    assert_image(&draw(0.0, 2.0), &texels, "brightness above 1 is capped");
    let want: Vec<Pixel> = texels
        .iter()
        .map(|t| [t[0] * 0.5, t[1] * 0.5, t[2] * 0.5, t[3]])
        .collect();
    assert_image(
        &draw(0.0, 0.5),
        &want,
        "brightness 0.5 scales the colour only",
    );
    // With noise: rgb += (hash - 0.5) * noise * alpha, hash in [0, 1): within 0.5 * 0.1 * 0.8 of the input.
    let noisy = draw(0.1, 1.0);
    let mut distinct = std::collections::BTreeSet::new();
    for p in &noisy {
        assert!((p[0] - 0.4).abs() <= 0.5 * 0.1 * 0.8 + 2e-3, "{p:?}");
        assert!((p[3] - 0.8).abs() <= 2e-3, "alpha is untouched: {p:?}");
        distinct.insert((p[0] * 4096.0) as i32);
    }
    assert!(
        distinct.len() > 4,
        "the noise varies per pixel: {distinct:?}"
    );
}

/// glitch.frag with time 0 and no distortion leaves the picture alone (the tear offset of -10 / 9000 of the
/// width is far below a pixel; glitch.frag's formulas).
fn glitch_is_the_identity_at_rest() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(4, 4);
    let texture = gpu.texture_f16(4, 4, &texels);
    let params = GlitchParams {
        time: 0.0,
        distort: 0.0,
        full_size: [4.0, 4.0],
    };
    let run = Run::new("glitch.frag", (4, 4))
        .params(&params)
        .tex(0, &texture);
    assert_image(&gpu.render(&run).remove(0), &texels, "glitch at rest");
}

/// Premultiplied blending (`ONE, ONE_MINUS_SRC_ALPHA`) of the surface shader over a background.
fn drawn_surfaces_blend_premultiplied() {
    let Some(gpu) = gpu() else { return };
    let texture = gpu.texture_f16(2, 2, &[[0.25, 0.0, 0.0, 0.5]; 4]);
    let params = SurfaceParams {
        alpha: 1.0,
        ..surface_params()
    };
    let mut run = Run::new("surface/surface.frag", (2, 2))
        .params(&params)
        .tex(0, &texture);
    run.blend = true;
    run.clear = [0.5, 0.5, 0.5, 1.0];
    // src + dst * (1 - src.a): (0.25 + 0.25, 0.25, 0.25, 0.5 + 0.5).
    assert_image(
        &gpu.render(&run).remove(0),
        &[[0.5, 0.25, 0.25, 1.0]; 4],
        "over",
    );
}

/// Effect finishes with neutral parameters (no refraction, roughness, strength or impulses, noise 0, brightness 1)
/// return the blurred image unchanged: every effect module runs and reads `tex` through the main sampler.
fn effect_finishes_are_neutral_without_effect() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(4, 4);
    let texture = gpu.texture_f16(4, 4, &texels);
    let glass = layouts::GlassParams {
        noise: 0.0,
        brightness: 1.0,
        glass_size: 40.0,
        ..Default::default()
    };
    for name in [
        "blur/frostfinish.frag",
        "blur/heatshimmerfinish.frag",
        "blur/prismfinish.frag",
        "blur/dropsfinish.frag",
        "blur/aurorafinish.frag",
    ] {
        let run = Run::new(name, (4, 4))
            .params(&glass)
            .tex(0, &texture)
            .tex(1, &texture);
        assert_image(&gpu.render(&run).remove(0), &texels, name);
    }
    let haze = layouts::HazeParams {
        brightness: 1.0,
        ..Default::default()
    };
    let run = Run::new("blur/hazefinish.frag", (4, 4))
        .params(&haze)
        .tex(0, &texture);
    assert_image(&gpu.render(&run).remove(0), &texels, "haze");
    let ripple = layouts::RippleParams {
        brightness: 1.0,
        ..Default::default()
    };
    let run = Run::new("blur/ripplefinish.frag", (4, 4))
        .params(&ripple)
        .tex(0, &texture);
    assert_image(&gpu.render(&run).remove(0), &texels, "ripple");
    let acrylic = layouts::AcrylicParams {
        brightness: 1.0,
        ..Default::default()
    };
    let run = Run::new("blur/acrylicfinish.frag", (4, 4))
        .params(&acrylic)
        .tex(0, &texture)
        .tex(1, &texture);
    assert_image(&gpu.render(&run).remove(0), &texels, "acrylic");
    let water = layouts::WaterFinishParams {
        brightness: 1.0,
        ..Default::default()
    };
    let run = Run::new("blur/waterfinish.frag", (4, 4))
        .params(&water)
        .tex(0, &texture)
        .tex(2, &texture);
    assert_image(&gpu.render(&run).remove(0), &texels, "water");
    let fluid = layouts::FluidFinishParams {
        brightness: 1.0,
        ..Default::default()
    };
    let run = Run::new("blur/fluidjarfinish.frag", (4, 4))
        .params(&fluid)
        .tex(0, &texture)
        .tex(1, &texture)
        .tex(2, &texture);
    assert_image(&gpu.render(&run).remove(0), &texels, "fluid jar");
}

/// ripplefinish.frag: one impulse displaces the picture along the ring's normal by `amplitude * wave * envelope *
/// (1 - progress)` (ripplefinish.frag's formulas, restated).
fn ripple_displaces_along_the_ring() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (16u32, 16u32);
    let texels = ramp(w, h);
    let texture = gpu.texture_f16(w, h, &texels);
    let mut impulses = [[0.0f32; 4]; layouts::MAX_RIPPLE_IMPULSES];
    // At (8, 8) in target pixels, aged half the duration: the ring has radius maxRadius / 2.
    impulses[0] = [8.0, 8.0, 0.5, 0.0];
    let params = layouts::RippleParams {
        ripple_params: [1.0, 8.0, 4.0, 3.0], // duration, maximum radius, wave width, amplitude
        ripple_count: 1,
        brightness: 1.0,
        ripple_impulses: impulses,
        ..Default::default()
    };
    let run = Run::new("blur/ripplefinish.frag", (w, h))
        .params(&params)
        .tex(0, &texture);
    let out = gpu.render(&run).remove(0);
    for (x, y) in pixels(w, h) {
        // v_texcoord * textureSize is the pixel's centre.
        let position = centre(x, y);
        let delta = [position[0] - 8.0, position[1] - 8.0];
        let distance = (delta[0] * delta[0] + delta[1] * delta[1]).sqrt();
        let progress = 0.5f32;
        let signed = distance - 8.0 * progress;
        let mut displacement = [0.0f32; 2];
        if signed.abs() < 4.0 {
            let direction = [delta[0] / distance.max(1.0), delta[1] / distance.max(1.0)];
            let envelope = 0.5 + 0.5 * (std::f32::consts::PI * signed.abs() / 4.0).cos();
            let wave = (std::f32::consts::TAU * signed / 4.0).cos();
            displacement = [
                direction[0] * wave * envelope * (1.0 - progress),
                direction[1] * wave * envelope * (1.0 - progress),
            ];
        }
        let length = (displacement[0] * displacement[0] + displacement[1] * displacement[1]).sqrt();
        if length > 1.0 {
            displacement = [displacement[0] / length, displacement[1] / length];
        }
        let uv = [
            (position[0] + displacement[0] * 3.0) / w as f32,
            (position[1] + displacement[1] * 3.0) / h as f32,
        ];
        let sx = ((uv[0].clamp(0.0, 1.0) * w as f32).floor() as i32).clamp(0, w as i32 - 1) as u32;
        let sy = ((uv[1].clamp(0.0, 1.0) * h as f32).floor() as i32).clamp(0, h as i32 - 1) as u32;
        // Skip the pixels whose displaced position sits within rounding distance of a texel boundary, where the
        // GPU's float and this model may pick different texels.
        let fx = uv[0] * w as f32;
        let fy = uv[1] * h as f32;
        if (fx - fx.round()).abs() < 0.02 || (fy - fy.round()).abs() < 0.02 {
            continue;
        }
        assert_pixel(
            out[(y * w + x) as usize],
            texels[(sy * w + sx) as usize],
            &format!("ripple ({x}, {y})"),
        );
    }
}

/// waterstep.frag: the state is (height, velocity) in R and G, stored as 0.5 + 0.5 * value; an impulse raises
/// the height with a Gaussian, a flat state stays flat.
fn water_step_integrates_an_impulse() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (8u32, 8u32);
    // Flat water: height 0 and velocity 0 are 0.5 in the encoding.
    let flat = gpu.texture_f16(w, h, &vec![[0.5, 0.5, 0.0, 1.0]; 64]);
    let mut impulses = [[0.0f32; 4]; layouts::MAX_WATER_IMPULSES];
    // One impulse in the middle: position (0.5, 0.5), radius 0.25, amplitude 0.5 (the water uniforms' xy, z, w).
    impulses[0] = [0.5, 0.5, 0.25, 0.5];
    let params = layouts::WaterStepParams {
        water_params: [1.0 / 60.0, 0.76, 0.95, 0.0],
        water_texel_size: [1.0 / w as f32, 1.0 / h as f32],
        water_impulse_count: 1,
        water_impulses: impulses,
        ..Default::default()
    };
    let run = Run::new("blur/waterstep.frag", (w, h))
        .params(&params)
        .tex(0, &flat);
    let out = gpu.render(&run).remove(0);
    for (x, y) in pixels(w, h) {
        // The step on a flat state changes nothing but the impulse: height = influence * 0.5 with
        // influence = exp(-|d|^2 / r^2) at the pixel's UV; edge fading multiplies the height by mix(0.9, 1, fade)
        // (waterstep.frag), fade = smoothstep(0, 0.04, edge distance).
        let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
        let d2 = (u - 0.5).powi(2) + (v - 0.5).powi(2);
        let influence = (-d2 / (0.25 * 0.25)).exp();
        let edge = u.min(1.0 - u).min(v.min(1.0 - v));
        let fade = smoothstep(0.0, 0.04, edge);
        let height = 0.0f32 * (0.9 + 0.1 * fade) + influence * 0.5;
        let want = [(0.5 * height + 0.5).clamp(0.0, 1.0), 0.5, 0.0, 1.0];
        assert_pixel(
            out[(y * w + x) as usize],
            want,
            &format!("water ({x}, {y})"),
        );
    }
    // The middle is raised above the rest.
    assert!(out[4 * 8 + 4][0] > out[0][0] + 0.05);
}

/// fluidjarinit.frag lays the particles out on the grid (fluidjarinit.frag's formulas): the particle with id 0
/// sits at the middle of the first cell, the storage texels past the particle count hold -1.
fn fluid_init_places_particles() {
    let Some(gpu) = gpu() else { return };
    // 4 x 3 particles on a 32 x 24 simulation: spacing (8, 8); 10 particles: the last row is partial.
    let params = layouts::FluidSimParams {
        fluid_jar_resolution: [32.0, 24.0],
        fluid_jar_grid_size: [4.0, 3.0],
        fluid_jar_particle_count: 10,
        ..Default::default()
    };
    // The storage is 4 texels per particle by gridSize (16 x 3).
    let run = Run::new("blur/fluidjarinit.frag", (16, 3)).params(&params);
    let out = gpu.render(&run).remove(0);
    // Particle 0 (cell (0, 0)), field 0: position (4, 4), velocity 0.
    assert_pixel(
        out[0],
        [4.0, 4.0, 0.0, 0.0],
        "particle 0, position and velocity",
    );
    // Field 1: pressure 0, density 5, smoothScale 1, divergence 0.
    assert_pixel(out[1], [0.0, 5.0, 1.0, 0.0], "particle 0, fluid state");
    // Particle 5 (cell (1, 1)): position (12, 12).
    assert_pixel(out[16 + 4], [12.0, 12.0, 0.0, 0.0], "particle 5");
    // Particle 9 (cell (1, 2), the last row has 2 particles: centred by half of the 2 missing cells): x = 12 +
    // 0.5 * 2 * 8 = 20, y = 20.
    assert_pixel(
        out[2 * 16 + 4],
        [20.0, 20.0, 0.0, 0.0],
        "particle 9 in the partial row",
    );
    // Particle 10 does not exist: -1 in all channels.
    assert_pixel(out[2 * 16 + 8], [-1.0; 4], "past the particle count");
}

/// The integer fluid passes write unsigned integers: fluidjartrackingresample copies the old ids and answers 0
/// outside the old image.
fn fluid_tracking_resample_copies_ids() {
    let Some(gpu) = gpu() else { return };
    let old: Vec<[u16; 4]> = (0..16).map(|i| [i + 1, 0, 7, 9]).collect();
    let texture = gpu.texture_u16(4, 4, &old);
    // New pixel (x, y) reads old (x + 1, y): transform xy = 1, zw = (1, 0) of the pixel's frag coordinate:
    // gl_FragCoord.xy * 1 + (1, 0) = (x + 1.5, y + 0.5), texel (x + 1, y); the last column falls outside.
    let params = layouts::FluidHistoryParams {
        fluid_jar_old_resolution: [4.0, 4.0],
        fluid_jar_history_transform: [1.0, 1.0, 1.0, 0.0],
        ..Default::default()
    };
    let mut run = Run::new("blur/fluidjartrackingresample.frag", (4, 4))
        .params(&params)
        .tex(0, &texture);
    run.format = UINT_FORMAT;
    run.clear = [5.0; 4];
    let out = gpu.render(&run).remove(0);
    for (x, y) in pixels(4, 4) {
        let want = if x + 1 < 4 {
            let t = old[(y * 4 + x + 1) as usize];
            t.map(f32::from)
        } else {
            [0.0; 4]
        };
        assert_pixel(
            out[(y * 4 + x) as usize],
            want,
            &format!("tracking resample ({x}, {y})"),
        );
    }
}

/// The settings hyperwm-vulkan's own colour-management cases use (an sRGB window on a PQ HDR target through
/// BT.709 to BT.2020, with tone mapping and the SDR modification).
fn hdr_settings() -> CmSettings {
    CmSettings {
        source_tf: TransferFunction::Srgb,
        target_tf: TransferFunction::St2084Pq,
        src_tf_range: TfRange {
            min: 0.2,
            max: 80.0,
        },
        dst_tf_range: TfRange {
            min: 0.005,
            max: 10000.0,
        },
        src_ref_luminance: 80.0,
        dst_ref_luminance: 200.0,
        convert_matrix: color_primaries::BT709.convert_matrix(&color_primaries::BT2020),
        needs_tonemap: true,
        tonemap_mode: 1,
        max_luminance: 1000.0,
        dst_max_luminance: 400.0,
        dst_primaries_2_xyz: color_primaries::BT2020.to_xyz(),
        needs_sdr_mod: true,
        sdr_saturation: 1.2,
        sdr_brightness_multiplier: 0.9,
    }
}

/// Premultiplied texels for the colour-management cases.
fn cm_texels() -> Vec<Pixel> {
    vec![
        [1.0, 1.0, 1.0, 1.0],
        [0.5, 0.5, 0.5, 1.0],
        [1.0, 0.0, 0.0, 1.0],
        [0.0, 1.0, 0.0, 1.0],
        [0.0, 0.0, 1.0, 1.0],
        [0.25, 0.75, 0.5, 1.0],
        [0.125, 0.0625, 0.03125, 0.5],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

/// The surface modules of every colour-management level compute what hyperwm-vulkan's Rust counterpart of
/// `doColorManagement` (cm.rs, checked against the specifications there) computes, mirror colour included.
fn colour_managed_surfaces_match_the_reference() {
    let Some(gpu) = gpu() else { return };
    let settings = hdr_settings();
    let texels = cm_texels();
    let texture = gpu.texture_f16(4, 2, &texels);
    let alpha = 0.8f32;
    let params = SurfaceParams {
        alpha,
        ..surface_params()
    };
    let f32_mat = |m: &cm::Mat3| m.map(|r| r.map(|v| f64::from(v as f32)));
    let reference = |tonemap: Option<bool>, sdr: bool, mirror: bool| CmParams {
        additional_alpha: f64::from(alpha),
        src_tf: settings.source_tf,
        dst_tf: settings.target_tf,
        convert_matrix: f32_mat(&settings.convert_matrix),
        src_tf_range: [
            f64::from(settings.src_tf_range.min),
            f64::from(settings.src_tf_range.max),
        ],
        dst_tf_range: [
            f64::from(settings.dst_tf_range.min),
            f64::from(settings.dst_tf_range.max),
        ],
        linear_noise: 0.0,
        icc: None,
        dst_xyz: f32_mat(&settings.dst_primaries_2_xyz),
        tonemap: tonemap.map(|alt| TonemapParams {
            max_luminance: f64::from(settings.max_luminance),
            dst_max_luminance: f64::from(settings.dst_max_luminance),
            dst_ref_luminance: f64::from(settings.dst_ref_luminance),
            src_ref_luminance: f64::from(settings.src_ref_luminance),
            tonemap_mode: settings.tonemap_mode,
            alt_tonemap: alt,
        }),
        sdr_mod: sdr.then_some((
            f64::from(settings.sdr_saturation),
            f64::from(settings.sdr_brightness_multiplier),
        )),
        mirror,
    };
    // (module, tone mapping: None, or Some(alternative curve), SDR modification, mirror)
    let levels: [(&str, Option<bool>, bool, bool); 9] = [
        ("surface/surface_cm.frag", None, false, false),
        ("surface/surface_cm_tm.frag", Some(false), false, false),
        ("surface/surface_cm_tm_alt.frag", Some(true), false, false),
        ("surface/surface_cm_sdr.frag", None, true, false),
        ("surface/surface_cm_tm_sdr.frag", Some(false), true, false),
        (
            "surface/surface_cm_tm_alt_sdr.frag",
            Some(true),
            true,
            false,
        ),
        ("surface/surface_cm_mirror.frag", None, false, true),
        (
            "surface/surface_cm_tm_sdr_mirror.frag",
            Some(false),
            true,
            true,
        ),
        (
            "surface/surface_cm_tm_alt_sdr_mirror.frag",
            Some(true),
            true,
            true,
        ),
    ];
    for (name, tonemap, sdr, mirror) in levels {
        let mut run = Run::new(name, (4, 2)).params(&params).tex(0, &texture);
        run.cm = Some(CmUniforms::from_settings(&settings));
        run.attachments = if mirror { 2 } else { 1 };
        let out = gpu.render(&run);
        let p = reference(tonemap, sdr, mirror);
        for (i, texel) in texels.iter().enumerate() {
            let input = texel.map(f64::from);
            let (want, want_mirror) = cm::do_color_management(input, &p);
            assert_pixel(
                out[0][i],
                want.map(|c| c as f32),
                &format!("{name} texel {i}"),
            );
            if let Some(want_mirror) = want_mirror {
                assert_pixel(
                    out[1][i],
                    want_mirror.map(|c| c as f32),
                    &format!("{name} mirror, texel {i}"),
                );
            }
        }
    }
}

/// The ICC module reads the LUT and the sampler of set 0 (an identity LUT leaves the linear colour), and its
/// mirror colour is the source in linear light encoded as sRGB (cm/cm_helpers.glsl).
fn the_icc_level_applies_the_lut() {
    let Some(gpu) = gpu() else { return };
    let settings = hdr_settings();
    let texels = cm_texels();
    let texture = gpu.texture_f16(4, 2, &texels);
    // An identity 2 x 2 x 2 LUT: corner (x, y, z) holds (x, y, z); the lookup's `(c * (N - 1) + 0.5) / N` puts
    // c at the interpolation weight c between the corner texels' centres.
    let lut_texels: Vec<Pixel> = (0..8)
        .map(|i| {
            [
                (i & 1) as f32,
                ((i >> 1) & 1) as f32,
                ((i >> 2) & 1) as f32,
                1.0,
            ]
        })
        .collect();
    let lut = gpu.lut(2, &lut_texels);
    let alpha = 0.8f32;
    let params = SurfaceParams {
        alpha,
        ..surface_params()
    };
    for mirror in [false, true] {
        let name = if mirror {
            "surface/surface_cm_icc_mirror.frag"
        } else {
            "surface/surface_cm_icc.frag"
        };
        let mut run = Run::new(name, (4, 2)).params(&params).tex(0, &texture);
        run.cm = Some(CmUniforms::from_settings_icc(&settings, 2.0));
        run.lut = Some(&lut);
        run.attachments = if mirror { 2 } else { 1 };
        let out = gpu.render(&run);
        for (i, texel) in texels.iter().enumerate() {
            // The straight colour in linear light (sRGB source), clamped to the LUT's domain, identity LUT,
            // then premultiplied with alpha * the texel's alpha.
            let a = f64::from(alpha) * f64::from(texel[3]);
            let straight = [0, 1, 2].map(|c| f64::from(texel[c]) / f64::from(texel[3]).max(0.001));
            let linear = cm::to_linear_rgb(straight, TransferFunction::Srgb);
            let want = [linear[0] * a, linear[1] * a, linear[2] * a, a].map(|c| c as f32);
            assert_pixel(out[0][i], want, &format!("icc texel {i}"));
            if mirror {
                let premultiplied = [linear[0] * a, linear[1] * a, linear[2] * a, a];
                let want = cm::from_linear_nit(premultiplied, TransferFunction::Srgb, [0.0, 1.0]);
                assert_pixel(
                    out[1][i],
                    want.map(|c| c as f32),
                    &format!("icc mirror texel {i}"),
                );
            }
        }
    }
    // The Rust reference's LUT sampling agrees with the identity (a check of the test's own premise).
    let data: Vec<[f32; 3]> = lut_texels.iter().map(|t| [t[0], t[1], t[2]]).collect();
    let rust = IccLut {
        size: 2,
        data: &data,
    };
    let (mapped, _) = cm::do_color_management(
        [0.5, 0.25, 0.125, 1.0],
        &CmParams {
            additional_alpha: 1.0,
            src_tf: TransferFunction::Linear,
            dst_tf: TransferFunction::Linear,
            convert_matrix: cm::IDENTITY,
            src_tf_range: [0.0, 1.0],
            dst_tf_range: [0.0, 1.0],
            linear_noise: 0.0,
            icc: Some(rust),
            dst_xyz: cm::IDENTITY,
            tonemap: None,
            sdr_mod: None,
            mirror: false,
        },
    );
    assert!(
        (mapped[0] - 0.5).abs() < 1e-6 && (mapped[1] - 0.25).abs() < 1e-6,
        "{mapped:?}"
    );
}

/// The shadow with colour management (`shadow_cm`) premultiplies in linear light of the framebuffer's transfer
/// function (`CmUniforms.targetTF`): shadow.glsl's `toLinearRGB`, `* alpha`, `fromLinearRGB`. The push colour (no
/// gradient) is the renderer's converted colour already: it is not converted again.
fn shadow_cm_premultiplies_in_linear_light() {
    let Some(gpu) = gpu() else { return };
    let size = 32u32;
    let params = ShadowParams {
        top_left: [8.0, 8.0],
        bottom_right: [24.0, 24.0],
        window_top_left: [8.0, 8.0],
        window_bottom_right: [24.0, 24.0],
        full_size: [32.0, 32.0],
        range: 8.0,
        shadow_power: 2.0,
        rounding_power: 2.0,
        alpha: 1.0,
        ..Default::default()
    };
    let mut run = Run::new("shadow_cm.frag", (size, size)).params(&params);
    run.push.color = [0.5, 0.25, 1.0, 1.0];
    run.cm = Some(CmUniforms {
        source_tf: 9,
        target_tf: 9,
        ..decoration_block(0.0, 80.0, 0.0, 80.0, 1.0)
    });
    let out = gpu.render(&run).remove(0);
    let a = (2.5f32 / 8.0).powi(2);
    let encode = |c: f32| {
        let linear = cm::to_linear_rgb([f64::from(c); 3], TransferFunction::Srgb)[0] as f32 * a;
        cm::from_linear_rgb([f64::from(linear); 3], TransferFunction::Srgb)[0] as f32
    };
    assert_pixel(
        out[2 * 32 + 16],
        [encode(0.5), encode(0.25), encode(1.0), a],
        "premultiplied in linear light",
    );
}

/// The decorations' colour-management block (the default description -> framebuffer conversion the renderer
/// passes): sRGB colours into a linear (ExtLinear) framebuffer, the SDR range `src` in nits, the framebuffer's range
/// `dst`, identity primaries, the SDR brightness `brightness`.
fn decoration_block(
    src_min: f32,
    src_max: f32,
    dst_min: f32,
    dst_max: f32,
    brightness: f32,
) -> CmUniforms {
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    CmUniforms {
        src_tf_range: [src_min, src_max],
        dst_tf_range: [dst_min, dst_max],
        sdr_saturation: 1.0,
        sdr_brightness_multiplier: brightness,
        source_tf: 9,
        target_tf: 5,
        convert_matrix: identity,
        target_primaries_xyz: identity,
        ..Default::default()
    }
}

/// The shadow's gradient colour in a linear (FP16) work buffer (HyperWM, docs/PICTURE.md, "Decoration colours"):
/// decoded from sRGB, placed in the SDR range and divided by the work buffer's 80-nit unit, then premultiplied, as
/// SDR windows are; upstream writes the encoded value.
fn shadow_cm_converts_the_gradient_into_a_linear_target() {
    let Some(gpu) = gpu() else { return };
    let size = 32u32;
    let mut gradient = [[0.0; 4]; 10];
    // OkLab L 0.5: 0.125 in linear light (encoded with sRGB by gradient.glsl, decoded with sourceTF sRGB).
    gradient[0] = [0.5, 0.0, 0.0, 1.0];
    let params = ShadowParams {
        gradient,
        gradient_length: 1,
        top_left: [8.0, 8.0],
        bottom_right: [24.0, 24.0],
        window_top_left: [8.0, 8.0],
        window_bottom_right: [24.0, 24.0],
        full_size: [32.0, 32.0],
        range: 8.0,
        shadow_power: 2.0,
        rounding_power: 2.0,
        alpha: 1.0,
        ..Default::default()
    };
    let a = (2.5f32 / 8.0).powi(2);
    // SDR white at 200 nits, black at 0: 0.125 is 25 nits, 25 / 80 in the work buffer; then the brightness.
    for (brightness, want) in [(1.0f32, 25.0f32 / 80.0), (1.5, 1.5 * 25.0 / 80.0)] {
        let mut run = Run::new("shadow_cm.frag", (size, size)).params(&params);
        run.cm = Some(decoration_block(0.0, 200.0, 0.0, 80.0, brightness));
        let out = gpu.render(&run).remove(0);
        assert_pixel(
            out[2 * 32 + 16],
            [want * a, want * a, want * a, a],
            &format!("shadow in linear light, brightness {brightness}"),
        );
    }
}

/// The inner glow's gradient colour in a linear (FP16) work buffer, as the shadow's (HyperWM, docs/PICTURE.md,
/// "Decoration colours"): the module reads the colour-management block in every variant.
fn inner_glow_converts_the_gradient_into_a_linear_target() {
    let Some(gpu) = gpu() else { return };
    let mut gradient = [[0.0; 4]; 10];
    gradient[0] = [0.5, 0.0, 0.0, 1.0];
    let params = GlowParams {
        gradient,
        gradient_length: 1,
        top_left: [0.0, 0.0],
        bottom_right: [16.0, 16.0],
        full_size: [16.0, 16.0],
        radius: 4.0,
        rounding_power: 2.0,
        range: 4.0,
        shadow_power: 2.0,
        alpha: 1.0,
        ..Default::default()
    };
    // Pixel (8, 0): alpha (1 - 0.5 / 4)^2 (inner_glow_hugs_the_edge).
    let a = (1.0f32 - 0.5 / 4.0).powi(2);
    let mut run = Run::new("inner_glow.frag", (16, 16)).params(&params);
    run.cm = Some(decoration_block(0.0, 200.0, 0.0, 80.0, 1.0));
    let out = gpu.render(&run).remove(0);
    let want = 25.0f32 / 80.0;
    assert_pixel(
        out[8],
        [want * a, want * a, want * a, a],
        "glow in linear light",
    );
    // An identity block (colour management off) keeps the encoded colour.
    let mut run = Run::new("inner_glow.frag", (16, 16)).params(&params);
    run.cm = Some(CmUniforms {
        target_tf: 9,
        ..decoration_block(0.0, 1.0, 0.0, 1.0, 1.0)
    });
    let out = gpu.render(&run).remove(0);
    let c = srgb_encode(0.125);
    assert_pixel(
        out[8],
        [c * a, c * a, c * a, a],
        "glow without colour management",
    );
}

/// The id packed in a texel's two channels (`fluidJarEncodeId`: `id + 1` as low and high 16 bits, 0 for none).
fn decode_id(low: f32, high: f32) -> i64 {
    i64::from(low as u32 | ((high as u32) << 16)) - 1
}

/// The fluid jar's passes in their order (the fluid jar renderer: particle step, graph step, tracking step, visual step) on a
/// 4 x 3 grid of particles at rest in a 32 x 24 simulation: the graph finds each particle's four direct
/// neighbours, the tracking assigns every pixel the particle of its cell, the step applies gravity only (nothing
/// has pressure or velocity yet) and the visual field peaks at the particles.
fn the_fluid_jar_passes_run_in_sequence() {
    let Some(gpu) = gpu() else { return };
    let (grid_x, grid_y) = (4u32, 3u32);
    let count = grid_x * grid_y;
    let resolution = [32.0f32, 24.0];
    let params = |dt: f32| layouts::FluidSimParams {
        fluid_jar_resolution: resolution,
        fluid_jar_grid_size: [grid_x as f32, grid_y as f32],
        fluid_jar_particle_count: count as i32,
        fluid_jar_dt: dt,
        fluid_jar_mass: 1.4,
        fluid_jar_frame: 7,
        fluid_jar_visual_response: 1.0,
        ..Default::default()
    };

    // Initialisation: 4 texels per particle.
    let init = gpu
        .render(&Run::new("blur/fluidjarinit.frag", (grid_x * 4, grid_y)).params(&params(3.0)))
        .remove(0);
    let particles = gpu.texture_f16(grid_x * 4, grid_y, &init);
    let id_of = |x: u32, y: u32| (x / 8) + (y / 8) * grid_x;

    // The graph: 8 texels per particle (4 directions x 2 pairs of neighbour ids), from an empty graph.
    let empty_graph = gpu.texture_u16(
        grid_x * 8,
        grid_y,
        &vec![[0; 4]; (grid_x * 8 * grid_y) as usize],
    );
    let mut run = Run::new("blur/fluidjargraph.frag", (grid_x * 8, grid_y))
        .params(&params(3.0))
        .tex(0, &particles)
        .tex(1, &empty_graph);
    run.format = UINT_FORMAT;
    let graph = gpu.render(&run).remove(0);
    for (x, y) in pixels(grid_x * 8, grid_y) {
        let (cell, field) = (x / 8, x % 8);
        let id = (cell + y * grid_x) as i64;
        let (column, row) = (i64::from(cell), i64::from(y));
        let (direction, pair) = (field / 2, field % 2);
        // The nearest particle in each direction is the adjacent one, 8 away (the others are farther): right is
        // id + 1, left id - 1, "down" (larger y) id + 4, "up" id - 4, where the grid has them.
        let want = match direction {
            0 if column < 3 => id + 1,
            1 if column > 0 => id - 1,
            2 if row < 2 => id + 4,
            3 if row > 0 => id - 4,
            _ => -1,
        };
        let texel = graph[(y * grid_x * 8 + x) as usize];
        if pair == 0 {
            assert_eq!(
                decode_id(texel[0], texel[1]),
                want,
                "nearest in direction {direction} of particle {id}"
            );
        }
        for id_pair in [(texel[0], texel[1]), (texel[2], texel[3])] {
            let found = decode_id(id_pair.0, id_pair.1);
            assert!(
                (-1..i64::from(count)).contains(&found),
                "neighbour {found} of particle {id}"
            );
        }
    }
    let graph_texels: Vec<[u16; 4]> = graph.iter().map(|t| t.map(|c| c as u16)).collect();
    let graph = gpu.texture_u16(grid_x * 8, grid_y, &graph_texels);

    // The tracking: every pixel of the simulation gets the particle whose cell holds it (the nearest, the particles
    // sitting at the cells' centres).
    let (width, height) = (resolution[0] as u32, resolution[1] as u32);
    let empty_tracking = gpu.texture_u16(width, height, &vec![[0; 4]; (width * height) as usize]);
    let mut run = Run::new("blur/fluidjartrack.frag", (width, height))
        .params(&params(3.0))
        .tex(0, &particles)
        .tex(1, &graph)
        .tex(2, &empty_tracking);
    run.format = UINT_FORMAT;
    let tracking = gpu.render(&run).remove(0);
    for (x, y) in pixels(width, height) {
        let texel = tracking[(y * width + x) as usize];
        assert_eq!(
            decode_id(texel[0], texel[1]),
            i64::from(id_of(x, y)),
            "tracked particle at ({x}, {y})"
        );
        assert_eq!((texel[2], texel[3]), (0.0, 0.0));
    }
    let tracking_texels: Vec<[u16; 4]> = tracking.iter().map(|t| t.map(|c| c as u16)).collect();
    let tracking = gpu.texture_u16(width, height, &tracking_texels);

    // The step: with no pressure and no velocity the only force is (0, -0.001): velocity = force * dt, the
    // position moves by velocity * dt (fluidjarstep.frag; the speed limiter is 4e-11 at these speeds). With dt = 30
    // that is -0.03 and -0.9 in y. Pressure stays 0 (the density term of waterPressure is below 1).
    let step = gpu
        .render(
            &Run::new("blur/fluidjarstep.frag", (grid_x * 4, grid_y))
                .params(&params(30.0))
                .tex(0, &particles)
                .tex(1, &graph),
        )
        .remove(0);
    for id in 0..count {
        let (cell_x, cell_y) = (id % grid_x, id / grid_x);
        let row_start = (cell_y * grid_x * 4) as usize;
        let motion = step[row_start + (cell_x * 4) as usize];
        let state = step[row_start + (cell_x * 4 + 1) as usize];
        let at = [(cell_x as f32 + 0.5) * 8.0, (cell_y as f32 + 0.5) * 8.0];
        assert!(
            (motion[0] - at[0]).abs() < 0.02,
            "particle {id} x: {motion:?}"
        );
        assert!(
            (motion[1] - (at[1] - 0.9)).abs() < 0.02,
            "particle {id} y: {motion:?}"
        );
        assert!(
            motion[2].abs() < 1e-3 && (motion[3] + 0.03).abs() < 1e-3,
            "particle {id} velocity: {motion:?}"
        );
        assert_eq!(state[0], 0.0, "pressure");
        assert!(state[1] > 0.009 && state[1] < 0.04, "density {state:?}");
    }

    // The visual: the field is strong at a particle (its own contribution is exp(-0.055 * 0.5) at half a pixel off
    // the centre, plus the neighbours'), stays within [0, 1], and there is no flow.
    let previous = gpu.texture_f16(width, height, &vec![[0.0; 4]; (width * height) as usize]);
    let visual = gpu
        .render(
            &Run::new("blur/fluidjarvisual.frag", (width, height))
                .params(&params(3.0))
                .tex(0, &particles)
                .tex(1, &graph)
                .tex(2, &tracking)
                .tex(3, &previous),
        )
        .remove(0);
    let at_particle = visual[(4 * width + 4) as usize];
    // field = 1 - exp(-sum) with sum about 1.07; the response 1 - 0.15 = 0.85 of the first frame: 0.56.
    assert!(
        at_particle[3] > 0.45 && at_particle[3] < 0.7,
        "visual alpha {at_particle:?}"
    );
    assert!(
        at_particle[0].abs() < 1e-3 && at_particle[1].abs() < 1e-3,
        "flow {at_particle:?}"
    );
    assert!(
        visual
            .iter()
            .all(|t| t.iter().all(|c| c.is_finite()) && (0.0..=1.0).contains(&t[3]))
    );
}

/// blur1.glsl's vibrancy: the saturation boost of `rgb2hsl`, `doubleCircleSigmoid` and `hsl2rgb`, restated from the
/// shader file (the hue sector masks use `equal`/`notEqual` on the largest channel).
fn ref_vibrancy(color: [f32; 4], vibrancy: f32, darkness: f32, passes: f32) -> [f32; 4] {
    const PR: f32 = 0.299;
    const PG: f32 = 0.587;
    const PB: f32 = 0.114;
    const A: f32 = 0.93;
    const B: f32 = 0.11;
    const C: f32 = 0.66;
    let alpha = color[3];
    let straight = [color[0] / alpha, color[1] / alpha, color[2] / alpha];
    let [r, g, b] = straight;
    let darkness1 = 1.0 - darkness;
    // rgb2hsl
    let minc = r.min(g.min(b));
    let maxc = r.max(g.max(b));
    let delta = maxc - minc;
    let lum = (minc + maxc) * 0.5;
    let mut sat = 0.0;
    let mut hue = 0.0;
    if lum > 0.0 && lum < 1.0 {
        let mul = if lum < 0.5 { lum } else { 1.0 - lum };
        sat = delta / (mul * 2.0);
    }
    if delta > 0.0 {
        let masks = [
            f32::from(u8::from(maxc == r && maxc != g)),
            f32::from(u8::from(maxc == g && maxc != b)),
            f32::from(u8::from(maxc == b && maxc != r)),
        ];
        let adds = [
            (g - b) / delta,
            2.0 + (b - r) / delta,
            4.0 + (r - g) / delta,
        ];
        hue = (adds[0] * masks[0] + adds[1] * masks[1] + adds[2] * masks[2]) / 6.0;
        if hue < 0.0 {
            hue += 1.0;
        }
    }
    // doubleCircleSigmoid(sqrt(...), 0.8 * darkness1)
    let x = (r * r * PR + g * g * PG + b * b * PB).sqrt();
    let a = (0.8 * darkness1).clamp(0.0, 1.0);
    let perceived = if x <= a {
        a - (a * a - x * x).sqrt()
    } else {
        a + ((1.0 - a).powi(2) - (x - 1.0).powi(2)).sqrt()
    };
    let b1 = B * darkness1;
    let boost = if sat > 0.0 {
        smoothstep(
            b1 - C * 0.5,
            b1 + C * 0.5,
            1.0 - ((1.0 - sat * A.cos()).powi(2) + (1.0 - perceived * A.sin()).powi(2)),
        )
    } else {
        0.0
    };
    let saturation = (sat + boost * vibrancy / passes).clamp(0.0, 1.0);
    // hsl2rgb
    let (onethird, twothird, sixth) = (1.0 / 3.0, 2.0 / 3.0, 6.0);
    let mut xt = if hue < onethird {
        [sixth * (onethird - hue), sixth * hue, 0.0]
    } else if hue < twothird {
        [0.0, sixth * (twothird - hue), sixth * (hue - onethird)]
    } else {
        [sixth * (hue - twothird), 0.0, sixth * (1.0 - hue)]
    };
    xt = xt.map(|v: f32| v.min(1.0));
    let ct = xt.map(|v| 2.0 * saturation * v + (1.0 - saturation));
    let rgb = ct.map(|v| {
        if lum >= 0.5 {
            (1.0 - lum) * v + (2.0 * lum - 1.0)
        } else {
            lum * v
        }
    });
    [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha]
}

/// blur1.frag with vibrancy: the colour is boosted in saturation by blur1.glsl's formula (a tie for the largest
/// channel takes the second sector; grey has no saturation to boost).
fn blur1_vibrancy_boosts_saturation() {
    let Some(gpu) = gpu() else { return };
    // Straight colours in sixteenths with alpha 0.75: the premultiplied values are exact in half precision.
    let straight = [
        [0.8125, 0.3125, 0.1875],
        [0.1875, 0.5625, 0.875],
        [0.5, 0.5, 0.5],
        [0.875, 0.875, 0.125],
    ];
    let premultiplied: Vec<Pixel> = straight
        .iter()
        .map(|c| [c[0] * 0.75, c[1] * 0.75, c[2] * 0.75, 0.75])
        .collect();
    // blur1 reads at v_texcoord * 2: on a 4 x 1 target, pixel k reads u = (k + 0.5) / 2, which an 8 x 1 strip whose
    // texel 4k + 2 holds colour k (k = 0 and 1; beyond u = 1 the sampler clamps to the last texel) turns into
    // texel floor(8u) = 4k + 2. The strip is the four colours at texels 2, 6, 7 (clamped) and 7.
    let mut strip = vec![[0.0; 4]; 8];
    strip[2] = premultiplied[0];
    strip[6] = premultiplied[1];
    strip[7] = premultiplied[2];
    let texture = gpu.texture_f16(8, 1, &strip);
    // halfpixel 0: all five taps read the same texel, which blur1 returns before the boost.
    let params = Blur1Params {
        halfpixel: [0.0, 0.0],
        radius: 1.0,
        passes: 2,
        vibrancy: 0.17,
        vibrancy_darkness: 0.0,
        ..Default::default()
    };
    let run = Run::new("blur/blur1.frag", (4, 1))
        .params(&params)
        .tex(0, &texture);
    let out = gpu.render(&run).remove(0);
    let inputs = [
        premultiplied[0],
        premultiplied[1],
        premultiplied[2],
        premultiplied[2],
    ];
    for (k, input) in inputs.iter().enumerate() {
        assert_pixel(
            out[k],
            ref_vibrancy(*input, 0.17, 0.0, 2.0),
            &format!("vibrancy pixel {k}"),
        );
    }
    // The boost is real for a saturated colour, and nil for the grey.
    let boosted = ref_vibrancy(premultiplied[0], 0.17, 0.0, 2.0);
    assert!(
        (boosted[0] - premultiplied[0][0]).abs() > 1e-3,
        "{boosted:?}"
    );
    assert_pixel(out[2], premultiplied[2], "grey is untouched");
    // The tie case (red equals green, the largest) goes through the same reference.
    let tie = gpu.texture_f16(8, 1, &[premultiplied[3]; 8]);
    let run = Run::new("blur/blur1.frag", (4, 1))
        .params(&params)
        .tex(0, &tie);
    let out = gpu.render(&run).remove(0);
    assert_pixel(
        out[1],
        ref_vibrancy(premultiplied[3], 0.17, 0.0, 2.0),
        "tie of the largest channels",
    );
}

/// surface.frag with MOTION_BLUR: `motionBlurSample` averages the window at `samples` boxes between the previous
/// and the current position (motion_blur.glsl); outside a box a sample adds nothing.
fn surface_motion_blur_averages_the_boxes() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(4, 4);
    let texture = gpu.texture_f16(4, 4, &texels);
    let params = SurfaceParams {
        flags: layouts::SURFACE_RGBA | layouts::SURFACE_MOTION_BLUR,
        motion_samples: 2,
        motion_prev_box: [2.0, 0.0, 4.0, 4.0],
        motion_curr_box: [0.0, 0.0, 4.0, 4.0],
        motion_source_box: [0.0, 0.0, 4.0, 4.0],
        motion_source_tex_origin: [0.0, 0.0],
        motion_source_tex_size: [4.0, 4.0],
        ..surface_params()
    };
    let run = Run::new("surface/surface.frag", (4, 4))
        .params(&params)
        .tex(0, &texture);
    let out = gpu.render(&run).remove(0);
    // Sample 0 is the current box; sample 1 (t = 1 / 2) the box at x = 1. Pixel (x, y) shows texel (x, y) from the
    // first and texel (x - 1, y) from the second (none at x = 0), each averaged over 2 samples.
    let want: Vec<Pixel> = pixels(4, 4)
        .map(|(x, y)| {
            let first = texels[(y * 4 + x) as usize];
            let second = if x >= 1 {
                texels[(y * 4 + x - 1) as usize]
            } else {
                [0.0; 4]
            };
            [0, 1, 2, 3].map(|c| (first[c] + second[c]) / 2.0)
        })
        .collect();
    assert_image(&out, &want, "motion blur");
}

/// waterfinish.frag: the displacement follows the water surface's slope (waterfinish.frag's formulas): a height that
/// grows to the right by 0.4 per unit u pushes the picture left by `gradient * refraction`.
fn water_finish_follows_the_slope() {
    let Some(gpu) = gpu() else { return };
    let texels = ramp(8, 8);
    let texture = gpu.texture_f16(8, 8, &texels);
    // R(u) = 0.5 + 0.2 (u - 0.5) at the texel centres of a 4 x 4 state: the decoded height 2R - 1 = 0.4 (u - 0.5).
    let state: Vec<Pixel> = pixels(4, 4)
        .map(|(x, _)| {
            let u = (x as f32 + 0.5) / 4.0;
            [0.5 + 0.2 * (u - 0.5), 0.5, 0.0, 1.0]
        })
        .collect();
    let water = gpu.texture_f16(4, 4, &state);
    let params = layouts::WaterFinishParams {
        water_extent: [0.0, 0.0, 8.0, 8.0],
        water_texel_size: [0.25, 0.25],
        water_refraction: 4.0,
        water_enabled: 1,
        brightness: 1.0,
        ..Default::default()
    };
    let run = Run::new("blur/waterfinish.frag", (8, 8))
        .params(&params)
        .tex(0, &texture)
        .tex(2, &water);
    let out = gpu.render(&run).remove(0);
    // At the middle columns the taps u -/+ 0.25 stay inside the state's linear range: left - right = -0.4 * 0.5 =
    // -0.2 in x, nothing in y; the shift is gradient * refraction / texSize = -0.2 * 4 = -0.8 pixels: texel x - 1.
    for x in [3u32, 4] {
        for y in 0..8u32 {
            assert_pixel(
                out[(y * 8 + x) as usize],
                texels[(y * 8 + x - 1) as usize],
                &format!("water ({x}, {y})"),
            );
        }
    }
}

/// The `_cm` finish modules convert with `effectSourceTF` and `effectTargetTF` of their block, not with the pair in
/// CmUniforms (docs/PICTURE.md section 9): with 0 and 0 (never-set uniforms) the transfer functions are
/// skipped; with sRGB and gamma 2.8 the colour is converted, as hyperwm-vulkan's reference does.
fn effect_finishes_convert_with_their_own_transfer_functions() {
    let Some(gpu) = gpu() else { return };
    let texels = vec![
        [0.125, 0.25, 0.5, 0.5],
        [0.25, 0.25, 0.25, 1.0],
        [0.5, 0.0, 0.125, 1.0],
        [0.0, 0.0, 0.0, 1.0],
    ];
    let texture = gpu.texture_f16(2, 2, &texels);
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    // CmUniforms carries another pair (gamma 2.2 both ways): were it read, the colours would come out unchanged.
    let cm = CmUniforms {
        src_tf_range: [0.0, 1.0],
        dst_tf_range: [0.0, 1.0],
        source_tf: 2,
        target_tf: 2,
        convert_matrix: identity,
        target_primaries_xyz: identity,
        ..Default::default()
    };
    let reference = |source: TransferFunction, target: TransferFunction| -> Vec<Pixel> {
        let p = CmParams {
            additional_alpha: 1.0,
            src_tf: source,
            dst_tf: target,
            convert_matrix: cm::IDENTITY,
            src_tf_range: [0.0, 1.0],
            dst_tf_range: [0.0, 1.0],
            linear_noise: 0.0,
            icc: None,
            dst_xyz: cm::IDENTITY,
            tonemap: None,
            sdr_mod: None,
            mirror: false,
        };
        texels
            .iter()
            .map(|t| {
                cm::do_color_management(t.map(f64::from), &p)
                    .0
                    .map(|c| c as f32)
            })
            .collect()
    };
    let glass = layouts::GlassParams {
        brightness: 1.0,
        glass_size: 40.0,
        effect_source_tf: 9,
        effect_target_tf: 3,
        ..Default::default()
    };
    let mut run = Run::new("blur/frostfinish_cm.frag", (2, 2))
        .params(&glass)
        .tex(0, &texture);
    run.cm = Some(cm);
    let out = gpu.render(&run).remove(0);
    assert_image(
        &out,
        &reference(TransferFunction::Srgb, TransferFunction::Gamma28),
        "frost, sRGB to gamma 2.8",
    );
    assert!(
        (out[1][0] - 0.25).abs() > 0.05,
        "the conversion is visible: {:?}",
        out[1]
    );

    // Never-set 0 and 0: no transfer function, the colour passes through (the identity matrix).
    let glass = layouts::GlassParams {
        effect_source_tf: 0,
        effect_target_tf: 0,
        ..glass
    };
    let mut run = Run::new("blur/frostfinish_cm.frag", (2, 2))
        .params(&glass)
        .tex(0, &texture);
    run.cm = Some(cm);
    assert_image(
        &gpu.render(&run).remove(0),
        &texels,
        "effect transfer functions 0 and 0",
    );

    // The plain finish reads CmUniforms' pair (as the compiled-in SOURCE_TF and TARGET_TF).
    let finish = BlurFinishParams {
        brightness: 1.0,
        ..Default::default()
    };
    let mut run = Run::new("blur/blurfinish_cm.frag", (2, 2))
        .params(&finish)
        .tex(0, &texture);
    run.cm = Some(CmUniforms {
        source_tf: 9,
        target_tf: 3,
        ..cm
    });
    let out = gpu.render(&run).remove(0);
    assert_image(
        &out,
        &reference(TransferFunction::Srgb, TransferFunction::Gamma28),
        "blurfinish_cm, sRGB to gamma 2.8",
    );
}

// ---------------------------------------------------------------------------------------------------------------
// The glass-family finishes (frostfinish, heatshimmerfinish, prismfinish, dropsfinish, aurorafinish, hazefinish,
// acrylicfinish). Each case restates the shader's formulas in Rust (f32, like the GPU; the hash included) and
// compares every pixel of a draw with the restated result. The cases are built so that the GPU's derivative
// instructions cannot matter: the quad covers the target, so `dFdx(v_texcoord)` is (1 / width, 0) and
// `dFdy(v_texcoord)` is (0, 1 / height); `fwidth` and the derivatives of a surface are used only where a large
// `glassSize` makes the per-pixel change of the function negligible (or the model takes the same difference).
// The main sampler is linear (clamp to edge) and the model interpolates the texels bilinearly, so that no
// texel boundary is ambiguous.

#[derive(Clone, Copy, Debug)]
struct V2 {
    x: f32,
    y: f32,
}

#[derive(Clone, Copy, Debug)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}

fn v2(x: f32, y: f32) -> V2 {
    V2 { x, y }
}

fn v3(x: f32, y: f32, z: f32) -> V3 {
    V3 { x, y, z }
}

macro_rules! vec_ops {
    ($t:ident, $($f:ident),+) => {
        impl std::ops::Add for $t {
            type Output = $t;
            fn add(self, o: $t) -> $t {
                $t { $($f: self.$f + o.$f),+ }
            }
        }
        impl std::ops::Sub for $t {
            type Output = $t;
            fn sub(self, o: $t) -> $t {
                $t { $($f: self.$f - o.$f),+ }
            }
        }
        impl std::ops::Mul<f32> for $t {
            type Output = $t;
            fn mul(self, s: f32) -> $t {
                $t { $($f: self.$f * s),+ }
            }
        }
        impl std::ops::Mul<$t> for $t {
            type Output = $t;
            fn mul(self, o: $t) -> $t {
                $t { $($f: self.$f * o.$f),+ }
            }
        }
        impl std::ops::Div<f32> for $t {
            type Output = $t;
            fn div(self, s: f32) -> $t {
                $t { $($f: self.$f / s),+ }
            }
        }
        impl std::ops::Div<$t> for $t {
            type Output = $t;
            fn div(self, o: $t) -> $t {
                $t { $($f: self.$f / o.$f),+ }
            }
        }
        #[allow(dead_code)]
        impl $t {
            fn dot(self, o: $t) -> f32 {
                0.0 $(+ self.$f * o.$f)+
            }
            fn length(self) -> f32 {
                self.dot(self).sqrt()
            }
            fn map(self, f: impl Fn(f32) -> f32) -> $t {
                $t { $($f: f(self.$f)),+ }
            }
        }
    };
}

vec_ops!(V2, x, y);
vec_ops!(V3, x, y, z);

/// GLSL `fract`.
fn fract(x: f32) -> f32 {
    x - x.floor()
}

/// GLSL `mix`.
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a * (1.0 - t) + b * t
}

fn mix3(a: V3, b: V3, t: f32) -> V3 {
    a * (1.0 - t) + b * t
}

/// GLSL `step`.
fn step(edge: f32, x: f32) -> f32 {
    if x < edge { 0.0 } else { 1.0 }
}

/// GLSL `sign`.
fn sign(x: f32) -> f32 {
    if x > 0.0 {
        1.0
    } else if x < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn clamp2(v: V2, low: V2, high: V2) -> V2 {
    v2(v.x.clamp(low.x, high.x), v.y.clamp(low.y, high.y))
}

fn rgb_of(pixel: Pixel) -> V3 {
    v3(pixel[0], pixel[1], pixel[2])
}

/// How `hash` evaluates its `dot`: 0 as written (every product and sum rounded), 1 to 3 with the products fused
/// into the sums in one of the orders a shader compiler may choose (a fused multiply-add rounds once). The hash's
/// result is only 1/512 fine (it is the fraction of a number around 10^4), so the contraction changes the hash
/// of most inputs by a few units of that, and with it the drops' cell contents; a case therefore asks
/// `contraction_robust` for a position where all four give the same drops.
static HASH_CONTRACTION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// blurFinish.glsl's `hash`.
fn hash(p: V2) -> f32 {
    let mut p3 = v3(
        fract(p.x * 1689.1984),
        fract(p.y * 1689.1984),
        fract(p.x * 1689.1984),
    );
    let b = v3(p3.y + 33.33, p3.z + 33.33, p3.x + 33.33);
    let d = match HASH_CONTRACTION.load(std::sync::atomic::Ordering::Relaxed) {
        1 => p3.z.mul_add(b.z, p3.y.mul_add(b.y, p3.x * b.x)),
        2 => p3.x.mul_add(b.x, p3.y.mul_add(b.y, p3.z * b.z)),
        3 => p3.z.mul_add(b.z, p3.x.mul_add(b.x, p3.y * b.y)),
        _ => p3.dot(b),
    };
    p3 = p3 + v3(d, d, d);
    fract((p3.x + p3.y) * p3.z)
}

/// The light of the glass finishes (`LIGHT_DIRECTION`).
const LIGHT: V2 = V2 {
    x: -0.451219,
    y: 0.892413,
};

const TAU: f32 = std::f32::consts::TAU;

/// A texture as the shader sees it: RGBA16F texels, linear filter, clamp to edge.
struct Img {
    width: u32,
    height: u32,
    texels: Vec<Pixel>,
}

impl Img {
    fn new(texels: &[Pixel], width: u32, height: u32) -> Img {
        let texels = texels
            .iter()
            .map(|t| t.map(|c| f16_to_f32(f32_to_f16(c))))
            .collect();
        Img {
            width,
            height,
            texels,
        }
    }

    /// `texture(sampler2D(tex, linearSampler), uv)`.
    fn sample(&self, uv: V2) -> Pixel {
        let sx = uv.x * self.width as f32 - 0.5;
        let sy = uv.y * self.height as f32 - 0.5;
        let (x0, y0) = (sx.floor(), sy.floor());
        let (fx, fy) = (sx - x0, sy - y0);
        let at = |x: f32, y: f32| {
            let xi = (x as i32).clamp(0, self.width as i32 - 1) as usize;
            let yi = (y as i32).clamp(0, self.height as i32 - 1) as usize;
            self.texels[yi * self.width as usize + xi]
        };
        let (a, b, c, d) = (
            at(x0, y0),
            at(x0 + 1.0, y0),
            at(x0, y0 + 1.0),
            at(x0 + 1.0, y0 + 1.0),
        );
        std::array::from_fn(|i| mix(mix(a[i], b[i], fx), mix(c[i], d[i], fx), fy))
    }
}

/// The blurred picture of the cases: premultiplied, alpha between 0.7 and 1, every texel distinct.
fn glass_blurred(width: u32, height: u32) -> Vec<Pixel> {
    pixels(width, height)
        .map(|(x, y)| {
            let (fx, fy) = (
                x as f32 / (width - 1) as f32,
                y as f32 / (height - 1) as f32,
            );
            let alpha = 0.7 + 0.3 * fy;
            let rgb = [0.15 + 0.7 * fx, 0.2 + 0.6 * fy, 0.85 - 0.5 * fx * fy];
            [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha]
        })
        .collect()
}

/// The sharp picture: another pattern than the blurred one, with a checker term.
fn glass_sharp(width: u32, height: u32) -> Vec<Pixel> {
    pixels(width, height)
        .map(|(x, y)| {
            let (fx, fy) = (
                x as f32 / (width - 1) as f32,
                y as f32 / (height - 1) as f32,
            );
            let alpha = 0.7 + 0.3 * fy;
            let rgb = [
                0.8 - 0.6 * fy,
                0.1 + 0.5 * fx + 0.15 * ((x + y) % 2) as f32,
                0.3 + 0.4 * fx * fy,
            ];
            [rgb[0] * alpha, rgb[1] * alpha, rgb[2] * alpha, alpha]
        })
        .collect()
}

/// blurFinish with noise 0: the colour times `min(1, brightness)`.
fn finish(c: Pixel, brightness: f32) -> Pixel {
    let m = brightness.min(1.0);
    [c[0] * m, c[1] * m, c[2] * m, c[3]]
}

/// glassFinish.glsl for a draw whose quad covers the target (`uv` is the pixel's centre in texture coordinates).
fn glass_finish_model(
    img: &Img,
    target: (u32, u32),
    uv: V2,
    normal: V2,
    refraction: f32,
    roughness: f32,
    brightness: f32,
) -> Pixel {
    let normal = normal / normal.length().max(1.0);
    let uv_step = v2(normal.x / target.0 as f32, normal.y / target.1 as f32);
    let displaced = clamp2(uv + uv_step * refraction, v2(0.0, 0.0), v2(1.0, 1.0));
    let mut pixel = img.sample(displaced);
    let emboss = normal.dot(LIGHT);
    let scale = 1.0 + emboss * roughness * 0.12;
    pixel[0] *= scale;
    pixel[1] *= scale;
    pixel[2] *= scale;
    finish(pixel, brightness)
}

/// A draw of a glass-family module on a linear main sampler.
fn glass_run<'a>(
    frag: &'a str,
    size: (u32, u32),
    params: &impl Std140Block,
    tex: &'a Tex,
    sharp: Option<&'a Tex>,
) -> Run<'a> {
    let mut run = Run::new(frag, size).params(params).tex(0, tex);
    if let Some(sharp) = sharp {
        run = run.tex(1, sharp);
    }
    run.main = Filter::Linear;
    run
}

/// Compares the pixels `want` answers for; returns how many it compared.
fn compare_image(
    out: &[Pixel],
    size: (u32, u32),
    what: &str,
    mut want: impl FnMut(u32, u32) -> Option<Pixel>,
) -> usize {
    let mut compared = 0;
    for (x, y) in pixels(size.0, size.1) {
        if let Some(want) = want(x, y) {
            assert_pixel(
                out[(y * size.0 + x) as usize],
                want,
                &format!("{what} ({x}, {y})"),
            );
            compared += 1;
        }
    }
    compared
}

/// The largest channel difference between two images.
fn max_difference(a: &[Pixel], b: &[Pixel]) -> f32 {
    a.iter()
        .zip(b)
        .flat_map(|(p, q)| (0..4).map(move |c| (p[c] - q[c]).abs()))
        .fold(0.0, f32::max)
}

fn linear_rgb(color: V3, tf: TransferFunction) -> V3 {
    let rgb = cm::to_linear_rgb([color.x as f64, color.y as f64, color.z as f64], tf);
    v3(rgb[0] as f32, rgb[1] as f32, rgb[2] as f32)
}

/// cm_helpers.glsl's `fromLinear` of a premultiplied colour with alpha `a`: returns the premultiplied colour.
fn from_linear(color: V3, a: f32, tf: TransferFunction) -> V3 {
    if tf == TransferFunction::ExtLinear || tf == TransferFunction::Linear {
        return color;
    }
    let rgb = color / a.max(0.001);
    let rgb = cm::from_linear_rgb([rgb.x as f64, rgb.y as f64, rgb.z as f64], tf);
    v3(rgb[0] as f32, rgb[1] as f32, rgb[2] as f32) * a
}

// --- heatshimmerfinish.frag ---------------------------------------------------------------------------------

/// `heatShimmerNormal`.
fn heat_shimmer_normal(position: V2, time: f32) -> V2 {
    let mut warped = position;
    warped.x += (position.y * 0.73 - time).sin() * 0.32;
    warped.y += (position.x * 0.41 + time).sin() * 0.12;
    let broad = warped.y * 1.15 + warped.x * 0.22 + time;
    let detail = warped.y * 2.37 - warped.x * 0.31 + time * 2.0;
    let cross = warped.x * 0.74 + warped.y * 0.41 - time;
    v2(
        broad.cos() * 0.46 + detail.cos() * 0.22 + cross.sin() * 0.09,
        cross.cos() * 0.09 + detail.sin() * 0.05,
    )
}

/// heatshimmerfinish.frag: the normal is the closed form `heatShimmerNormal(position)`, position =
/// (gl_FragCoord.xy - glassPosition) / glassSize; glassFinish.glsl displaces, embosses and dims.
fn heat_shimmer_waves_the_picture() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (8u32, 8u32);
    let blurred = glass_blurred(w, h);
    let texture = gpu.texture_f16(w, h, &blurred);
    let img = Img::new(&blurred, w, h);
    let (size, origin) = (3.0f32, [1.0f32, 2.0]);
    // (refraction, roughness, brightness, time): displacement and emboss, emboss only, displacement only.
    for (refraction, roughness, brightness, time) in [
        (2.5, 1.0, 0.75, 0.7),
        (0.0, 1.0, 1.0, 2.3),
        (3.0, 0.0, 1.0, 0.0),
    ] {
        let params = layouts::GlassParams {
            noise: 0.0,
            brightness,
            glass_refraction: refraction,
            glass_size: size,
            glass_roughness: roughness,
            glass_position: origin,
            time,
            ..Default::default()
        };
        let run = glass_run(
            "blur/heatshimmerfinish.frag",
            (w, h),
            &params,
            &texture,
            None,
        );
        let out = gpu.render(&run).remove(0);
        let what =
            format!("heat shimmer (refraction {refraction}, roughness {roughness}, time {time})");
        let compared = compare_image(&out, (w, h), &what, |x, y| {
            let frag = centre(x, y);
            let position = v2((frag[0] - origin[0]) / size, (frag[1] - origin[1]) / size);
            let uv = v2(frag[0] / w as f32, frag[1] / h as f32);
            let normal = heat_shimmer_normal(position, time);
            Some(glass_finish_model(
                &img,
                (w, h),
                uv,
                normal,
                refraction,
                roughness,
                brightness,
            ))
        });
        assert_eq!(compared, 64);
        // The effect is visible: the output differs from the dimmed, undisplaced picture.
        let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, brightness)).collect();
        assert!(
            max_difference(&out, &plain) > 0.02,
            "{what}: the effect shows"
        );
    }
}

// --- aurorafinish.frag --------------------------------------------------------------------------------------

/// `auroraSurface`: (height, curtain, colorMix).
fn aurora_surface(position: V2, time: f32) -> V3 {
    let vertical_warp =
        (position.y * 0.19 - time).sin() * 0.78 + (position.y * 0.43 + time * 2.0).sin() * 0.24;
    let warped_x = position.x + vertical_warp;
    let broad_phase = warped_x * 0.58 + time;
    let narrow_phase = warped_x * 1.07 - time * 2.0 + (position.y * 0.13 + time).sin() * 0.42;
    let mut broad = 0.5 + 0.5 * broad_phase.sin();
    let mut narrow = 0.5 + 0.5 * narrow_phase.sin();
    broad *= broad;
    narrow *= narrow;
    let vertical_light =
        0.72 + 0.28 * (position.y * 0.27 - time * 2.0 + (warped_x * 0.21).sin()).sin();
    let curtain = ((broad * 0.72 + narrow * 0.38) * vertical_light).clamp(0.0, 1.0);
    let color_mix = 0.5 + 0.5 * (warped_x * 0.31 - position.y * 0.09 + time * 3.0).sin();
    let height = broad * 0.68 + narrow * 0.31 + vertical_light * 0.1;
    v3(height, curtain, color_mix)
}

/// aurorafinish.frag: the normal is the surface height's screen-space derivative times `glassSize * 0.75` (the
/// model takes the one-pixel difference towards the next pixel; with glassSize 64 it differs from the GPU's
/// quad difference by the curvature over 128 pixels, well below the tolerance), the picture is displaced, tinted
/// in linear light with the palette and embossed.
fn aurora_tints_the_refracted_picture() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (6u32, 6u32);
    let blurred = glass_blurred(w, h);
    let texture = gpu.texture_f16(w, h, &blurred);
    let img = Img::new(&blurred, w, h);
    let (size, origin) = (64.0f32, [-1500.0f32, -1000.0]);
    let (colour1, colour2) = ([0.9f32, 0.2, 0.4, 0.8], [0.1f32, 0.7, 0.9, 0.6]);
    let (time, refraction, roughness, brightness, intensity) =
        (0.9f32, 8.0f32, 1.0f32, 0.8f32, 1.0f32);
    for tf in [TransferFunction::Linear, TransferFunction::Srgb] {
        let params = layouts::GlassParams {
            noise: 0.0,
            brightness,
            glass_refraction: refraction,
            glass_size: size,
            glass_roughness: roughness,
            glass_position: origin,
            time,
            aurora_intensity: intensity,
            aurora_color1: colour1,
            aurora_color2: colour2,
            aurora_transfer_function: tf.as_raw(),
            ..Default::default()
        };
        let run = glass_run("blur/aurorafinish.frag", (w, h), &params, &texture, None);
        let out = gpu.render(&run).remove(0);
        let what = format!("aurora ({})", tf.name());
        let compared = compare_image(&out, (w, h), &what, |x, y| {
            let frag = centre(x, y);
            let position = v2((frag[0] - origin[0]) / size, (frag[1] - origin[1]) / size);
            let uv = v2(frag[0] / w as f32, frag[1] / h as f32);
            let surface = aurora_surface(position, time);
            let step_x = aurora_surface(position + v2(1.0 / size, 0.0), time).x - surface.x;
            let step_y = aurora_surface(position + v2(0.0, 1.0 / size), time).x - surface.x;
            let mut normal = v2(step_x, step_y) * (size * 0.75);
            normal = normal / normal.length().max(1.0);
            let uv_step = v2(normal.x / w as f32, normal.y / h as f32);
            let displaced = clamp2(uv + uv_step * refraction, v2(0.0, 0.0), v2(1.0, 1.0));
            let colour = img.sample(displaced);
            let alpha = colour[3];
            let palette_rgb = mix3(
                v3(colour1[0], colour1[1], colour1[2]),
                v3(colour2[0], colour2[1], colour2[2]),
                surface.z,
            );
            let palette_a = mix(colour1[3], colour2[3], surface.z);
            let amount = (intensity * surface.y).clamp(0.0, 1.0);
            let mut linear = linear_rgb(rgb_of(colour) / alpha.max(0.001), tf);
            linear = mix3(
                linear,
                palette_rgb / palette_a.max(0.001),
                amount * palette_a * 0.3,
            );
            linear = linear + palette_rgb * (amount * 0.035);
            let emboss = normal.dot(LIGHT);
            linear = linear * (1.0 + emboss * roughness * 0.08);
            let premultiplied = from_linear(linear.map(|c| c.max(0.0)) * alpha, alpha, tf);
            Some(finish(
                [premultiplied.x, premultiplied.y, premultiplied.z, alpha],
                brightness,
            ))
        });
        assert_eq!(compared, 36);
        let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, brightness)).collect();
        assert!(
            max_difference(&out, &plain) > 0.02,
            "{what}: the effect shows"
        );
    }
}

// --- hazefinish.frag ----------------------------------------------------------------------------------------

/// `pearlColor`.
fn pearl_colour(phase: f32) -> V3 {
    const LUMA: V3 = V3 {
        x: 0.2126,
        y: 0.7152,
        z: 0.0722,
    };
    let cool = v3(0.55, 1.08, 1.35);
    let middle = v3(1.28, 0.86, 1.30);
    let warm = v3(1.40, 0.92, 0.58);
    let position = phase * 0.5 + 0.5;
    let colour = if position < 0.5 {
        mix3(cool, middle, position * 2.0)
    } else {
        mix3(middle, warm, (position - 0.5) * 2.0)
    };
    colour / colour.dot(LUMA).max(0.001)
}

/// `applyHaze`.
fn apply_haze(
    color: Pixel,
    uv: V2,
    intensity: f32,
    iridescence: f32,
    tf: TransferFunction,
) -> Pixel {
    const LUMA: V3 = V3 {
        x: 0.2126,
        y: 0.7152,
        z: 0.0722,
    };
    let intensity = intensity.clamp(0.0, 1.0);
    if intensity <= 0.0 || color[3] <= 0.001 {
        return color;
    }
    let alpha = color[3];
    let linear = linear_rgb((rgb_of(color) / alpha).map(|c| c.max(0.0)), tf);
    let luminance = linear.dot(LUMA).max(0.0);
    let phase = (uv - v2(0.5, 0.5)).dot(v2(1.28, -0.72)).clamp(-1.0, 1.0);
    let iridescence = iridescence.clamp(0.0, 1.0);
    let spectral_shift =
        (pearl_colour(phase) - v3(1.0, 1.0, 1.0)) * (luminance * iridescence * 0.65);
    let sheen = 1.0 + (1.0 - phase.abs()) * 0.08;
    let film = ((linear + spectral_shift) * sheen).map(|c| c.max(0.0));
    let mixed = mix3(linear, film, intensity);
    let out = from_linear(mixed.map(|c| c.max(0.0)) * alpha, alpha, tf);
    [out.x, out.y, out.z, alpha]
}

/// hazefinish.frag: the pearlescent film shifts the colours along a diagonal phase, in linear light of
/// `hazeTransferFunction`; zero intensity and fully transparent texels pass through.
fn haze_applies_the_pearl_film() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (8u32, 8u32);
    let mut blurred = glass_blurred(w, h);
    blurred[0] = [0.0; 4]; // a fully transparent texel returns early (`color.a <= 0.001`)
    let texture = gpu.texture_f16(w, h, &blurred);
    let img = Img::new(&blurred, w, h);
    let cases = [
        (0.8f32, 0.6f32, 0.8f32, TransferFunction::Srgb),
        (1.0, 1.0, 1.0, TransferFunction::Linear),
        (0.5, 1.0, 0.6, TransferFunction::Gamma22),
        (0.0, 1.0, 1.0, TransferFunction::Srgb),
    ];
    for (intensity, iridescence, brightness, tf) in cases {
        let params = layouts::HazeParams {
            noise: 0.0,
            brightness,
            haze_intensity: intensity,
            haze_iridescence: iridescence,
            haze_transfer_function: tf.as_raw(),
            ..Default::default()
        };
        let run = glass_run("blur/hazefinish.frag", (w, h), &params, &texture, None);
        let out = gpu.render(&run).remove(0);
        let what = format!(
            "haze (intensity {intensity}, iridescence {iridescence}, {})",
            tf.name()
        );
        let compared = compare_image(&out, (w, h), &what, |x, y| {
            let uv = v2((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            // The texel under the pixel centre: the bilinear sample is exact there.
            let texel = img.sample(uv);
            Some(finish(
                apply_haze(texel, uv, intensity, iridescence, tf),
                brightness,
            ))
        });
        assert_eq!(compared, 64);
        let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, brightness)).collect();
        if intensity > 0.0 {
            assert!(
                max_difference(&out, &plain) > 0.02,
                "{what}: the film shows"
            );
        } else {
            assert_image(&out, &plain, &what);
        }
    }
}

// --- acrylicfinish.frag -------------------------------------------------------------------------------------

fn acrylic_length(value: V2, power: f32) -> f32 {
    let value = value.map(f32::abs);
    (value.x.powf(power) + value.y.powf(power)).powf(1.0 / power)
}

fn rounded_box_sdf(position: V2, half_size: V2, radius: f32, power: f32) -> f32 {
    let radius = radius.clamp(0.0, half_size.x.min(half_size.y));
    let offset = position.map(f32::abs) - (half_size - v2(radius, radius));
    let outside = offset.map(|c| c.max(0.0));
    let corner = if outside.x > 0.0 || outside.y > 0.0 {
        acrylic_length(outside, power)
    } else {
        0.0
    };
    corner + offset.x.max(offset.y).min(0.0) - radius
}

fn smootherstep(edge0: f32, edge1: f32, value: f32) -> f32 {
    let p = ((value - edge0) / (edge1 - edge0).max(0.0001)).clamp(0.0, 1.0);
    p * p * p * (p * (p * 6.0 - 15.0) + 10.0)
}

fn nested_rounded_box_sdf(position: V2, half_size: V2, radius: f32, power: f32, inset: f32) -> f32 {
    let nested = (half_size - v2(inset, inset)).map(|c| c.max(0.001));
    let nested_radius = radius.clamp(0.0, nested.x.min(nested.y));
    rounded_box_sdf(position, nested, nested_radius, power)
}

fn rounded_profile_depth(
    position: V2,
    half_size: V2,
    radius: f32,
    power: f32,
    width: f32,
    boundary: f32,
) -> f32 {
    if boundary >= 0.0 {
        return 0.0;
    }
    if nested_rounded_box_sdf(position, half_size, radius, power, width) <= 0.0 {
        return width;
    }
    let (mut lower, mut upper) = (0.0f32, width);
    for _ in 0..8 {
        let middle = (lower + upper) * 0.5;
        if nested_rounded_box_sdf(position, half_size, radius, power, middle) <= 0.0 {
            lower = middle;
        } else {
            upper = middle;
        }
    }
    (lower + upper) * 0.5
}

fn rounded_profile_normal(position: V2, half_size: V2, radius: f32, power: f32, inset: f32) -> V2 {
    let nested = (half_size - v2(inset, inset)).map(|c| c.max(0.001));
    let nested_radius = radius.clamp(0.0, nested.x.min(nested.y));
    let corner =
        (position.map(f32::abs) - (nested - v2(nested_radius, nested_radius))).map(|c| c.max(0.0));
    let mut gradient;
    if corner.x > 0.0001 || corner.y > 0.0001 {
        if power <= 1.0001 {
            gradient = v2(
                if corner.x > 0.0001 { 1.0 } else { 0.0 },
                if corner.y > 0.0001 { 1.0 } else { 0.0 },
            );
        } else {
            gradient = v2(corner.x.powf(power - 1.0), corner.y.powf(power - 1.0));
        }
    } else {
        let edge_distance = nested - position.map(f32::abs);
        gradient = if edge_distance.x < edge_distance.y {
            v2(1.0, 0.0)
        } else {
            v2(0.0, 1.0)
        };
    }
    gradient = gradient * v2(sign(position.x), sign(position.y));
    gradient / gradient.length().max(0.0001)
}

fn available_texture_travel(origin: V2, direction: V2, minimum: V2, maximum: V2) -> f32 {
    let mut travel = 1e10f32;
    if direction.x > 0.000001 {
        travel = travel.min((maximum.x - origin.x) / direction.x);
    } else if direction.x < -0.000001 {
        travel = travel.min((minimum.x - origin.x) / direction.x);
    }
    if direction.y > 0.000001 {
        travel = travel.min((maximum.y - origin.y) / direction.y);
    } else if direction.y < -0.000001 {
        travel = travel.min((minimum.y - origin.y) / direction.y);
    }
    travel.max(0.0)
}

/// `applyAcrylic` for the pixel at `frag` of a target of `size` whose quad covers it; `None` for the pixels in the
/// antialiasing band of the shape's edge (|sdf| < 2.5), where `fwidth` decides how much of the effect shows.
fn acrylic_model(
    tex: &Img,
    sharp: &Img,
    size: (u32, u32),
    frag: V2,
    p: &layouts::AcrylicParams,
    brightness: f32,
) -> Option<Pixel> {
    const LUMA: V3 = V3 {
        x: 0.2126,
        y: 0.7152,
        z: 0.0722,
    };
    let tf = TransferFunction::from_raw(p.acrylic_transfer_function);
    let uv = v2(frag.x / size.0 as f32, frag.y / size.1 as f32);
    let blurred = tex.sample(uv);
    let effect = p.acrylic_strength.clamp(0.0, 1.0);
    if effect <= 0.0 {
        return Some(finish(blurred, brightness));
    }
    let half_size = v2(p.acrylic_extent[2], p.acrylic_extent[3]) * 0.5;
    let center = v2(p.acrylic_extent[0], p.acrylic_extent[1]) + half_size;
    let position = frag - center;
    let power = p.acrylic_rounding_power.clamp(1.0, 10.0);
    let minimum_half = half_size.x.min(half_size.y);
    let boundary_radius = p.acrylic_radius.clamp(0.0, minimum_half);
    let maximum_bulb = (minimum_half * 0.8).max(1.0);
    let bulb = p.acrylic_bulb.clamp(1.0, maximum_bulb);
    let boundary = rounded_box_sdf(position, half_size, boundary_radius, power);
    // `antialias` is at most the sum of two per-pixel changes of a distance field, 2; shape = 1 - smoothstep(-aa,
    // aa, sdf) is 1 below -2 and 0 above 2.
    if boundary > 2.5 {
        return Some(finish(blurred, brightness));
    }
    if boundary >= -2.5 {
        return None;
    }
    let dx = v2(1.0 / size.0 as f32, 0.0);
    let dy = v2(0.0, 1.0 / size.1 as f32);
    let depth = rounded_profile_depth(position, half_size, boundary_radius, power, bulb, boundary);
    let progress = (depth / bulb).clamp(0.0, 1.0);
    let clarity_core = smootherstep(0.25, 0.6, progress);
    let curvature = 1.0 - smootherstep(0.0, 1.0, progress);
    let lens = smootherstep(0.0, 0.08, progress) * (1.0 - smootherstep(0.16, 1.0, progress));
    let outer_rim = 1.0 - smootherstep(0.0, (bulb * 0.07).max(2.0), depth);
    let caustic = smootherstep(0.04, 0.13, progress) * (1.0 - smootherstep(0.22, 0.48, progress));
    let counter_rim =
        smootherstep(0.18, 0.34, progress) * (1.0 - smootherstep(0.42, 0.72, progress));

    let outward = rounded_profile_normal(position, half_size, boundary_radius, power, depth);
    let half_texel = v2(0.5 / tex.width as f32, 0.5 / tex.height as f32);
    let maximum_uv = v2(1.0, 1.0) - half_texel;
    let outward_uv = dx * outward.x + dy * outward.y;
    let maximum_refraction = p.acrylic_refraction.max(0.0);
    let available = available_texture_travel(uv, outward_uv, half_texel, maximum_uv);
    let edge_validity = smoothstep(0.0, maximum_refraction + 1.0, available);
    let safe_refraction = (maximum_refraction * edge_validity).min((available - 0.5).max(0.0));
    let displacement_pixels = outward * (safe_refraction * lens * effect);
    let displacement_uv = dx * displacement_pixels.x + dy * displacement_pixels.y;
    let aberration = p.acrylic_aberration.clamp(0.0, 0.25);
    let red_uv = clamp2(uv + displacement_uv, half_texel, maximum_uv);
    let green_uv = clamp2(
        uv + displacement_uv * (1.0 - aberration * 0.5),
        half_texel,
        maximum_uv,
    );
    let blue_uv = clamp2(
        uv + displacement_uv * (1.0 - aberration),
        half_texel,
        maximum_uv,
    );

    let output_alpha = blurred[3];
    let linear_of = |pixel: Pixel| linear_rgb(rgb_of(pixel) / pixel[3].max(0.001), tf);
    let mut acrylic_linear = linear_of(blurred);
    if lens > 0.0001 && safe_refraction > 0.0001 {
        let displaced = linear_of(tex.sample(green_uv));
        acrylic_linear = mix3(
            acrylic_linear,
            displaced,
            effect * curvature * edge_validity,
        );
    }
    let fresnel_transmission = mix(1.0, 0.84, curvature);
    let clarity = p.acrylic_clarity.clamp(0.0, 1.0) * effect * fresnel_transmission * clarity_core;
    if clarity > 0.0001 {
        let mut refracted = linear_of(sharp.sample(green_uv));
        if aberration > 0.0001 && lens > 0.0001 && safe_refraction > 0.0001 {
            refracted.x = linear_of(sharp.sample(red_uv)).x;
            refracted.z = linear_of(sharp.sample(blue_uv)).z;
        }
        acrylic_linear = mix3(acrylic_linear, refracted, clarity);
    }

    let tint = v3(p.acrylic_tint[0], p.acrylic_tint[1], p.acrylic_tint[2]);
    let thickness = mix(0.34, 1.0, curvature);
    let transmission = (-p.acrylic_tint[3] * effect * thickness).exp();
    acrylic_linear = acrylic_linear * transmission + tint * (1.0 - transmission);

    let normalise = |v: V3| v / v.dot(v).sqrt();
    let n = outward * (curvature * 2.15);
    let surface_normal = normalise(v3(n.x, n.y, 1.0));
    let light = normalise(v3(LIGHT.x, LIGHT.y, 0.72));
    let halfway = normalise(light + v3(0.0, 0.0, 1.0));
    let one_minus_nv = 1.0 - surface_normal.z.max(0.0);
    let fresnel = 0.0204 + 0.9796 * one_minus_nv.powf(5.0);
    let specular = surface_normal.dot(halfway).max(0.0).powf(40.0);
    let directional = outward.dot(LIGHT);
    let backdrop_luma = acrylic_linear.dot(LUMA);
    let normalised_luma = (backdrop_luma / p.acrylic_luminance_scale.max(0.001)).clamp(0.0, 1.0);
    let mut highlight = outer_rim * (0.045 + 0.12 * directional.max(0.0));
    highlight += caustic * (0.035 + 0.08 * directional.max(0.0));
    highlight += curvature * (0.08 * fresnel + 0.13 * specular);
    highlight *= effect * mix(1.0, 0.4, normalised_luma);
    let mut shadow = outer_rim * 0.09 * (-directional).max(0.0)
        + counter_rim * (0.025 + 0.05 * (-directional).max(0.0));
    shadow *= effect * mix(0.45, 1.0, normalised_luma);
    acrylic_linear = acrylic_linear * (1.0 - shadow);
    let scale = p.acrylic_luminance_scale;
    acrylic_linear = acrylic_linear + mix3(v3(scale, scale, scale), tint, 0.08) * highlight;

    let out = from_linear(
        acrylic_linear.map(|c| c.max(0.0)) * output_alpha,
        output_alpha,
        tf,
    );
    Some(finish([out.x, out.y, out.z, output_alpha], brightness))
}

/// acrylicfinish.frag: inside the shape the glass bulb displaces the blurred picture along the profile's normal,
/// brings in the sharp one with chromatic aberration, tints and lights the rim; outside the shape and with zero
/// strength the blurred picture passes unchanged.
fn acrylic_bulges_the_edge() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (32u32, 32u32);
    let blurred = glass_blurred(w, h);
    let sharp = glass_sharp(w, h);
    let texture = gpu.texture_f16(w, h, &blurred);
    let sharp_texture = gpu.texture_f16(w, h, &sharp);
    let (img, sharp_img) = (Img::new(&blurred, w, h), Img::new(&sharp, w, h));
    let base = layouts::AcrylicParams {
        acrylic_extent: [2.0, 2.0, 28.0, 28.0],
        acrylic_tint: [0.2, 0.4, 0.6, 0.5],
        acrylic_radius: 8.0,
        acrylic_rounding_power: 2.0,
        acrylic_refraction: 3.0,
        acrylic_bulb: 10.0,
        acrylic_clarity: 0.6,
        acrylic_aberration: 0.1,
        acrylic_strength: 1.0,
        acrylic_luminance_scale: 1.0,
        acrylic_transfer_function: TransferFunction::Gamma22.as_raw(),
        acrylic_enabled: 1,
        noise: 0.0,
        brightness: 1.0,
        ..Default::default()
    };
    let cases = [
        ("round corners, gamma 2.2", base),
        (
            "a superellipse, sRGB, partial strength, clear tint",
            layouts::AcrylicParams {
                acrylic_rounding_power: 3.0,
                acrylic_strength: 0.6,
                acrylic_tint: [0.7, 0.3, 0.2, 0.0],
                acrylic_aberration: 0.25,
                acrylic_transfer_function: TransferFunction::Srgb.as_raw(),
                brightness: 0.9,
                ..base
            },
        ),
        (
            "strength zero",
            layouts::AcrylicParams {
                acrylic_strength: 0.0,
                ..base
            },
        ),
    ];
    for (name, params) in cases {
        let run = glass_run(
            "blur/acrylicfinish.frag",
            (w, h),
            &params,
            &texture,
            Some(&sharp_texture),
        );
        let out = gpu.render(&run).remove(0);
        let compared = compare_image(&out, (w, h), &format!("acrylic, {name}"), |x, y| {
            let frag = v2(x as f32 + 0.5, y as f32 + 0.5);
            acrylic_model(&img, &sharp_img, (w, h), frag, &params, params.brightness)
        });
        assert!(
            compared > 300,
            "acrylic, {name}: {compared} pixels compared"
        );
        if params.acrylic_strength > 0.0 {
            let plain: Vec<Pixel> = blurred
                .iter()
                .map(|t| finish(*t, params.brightness))
                .collect();
            assert!(
                max_difference(&out, &plain) > 0.02,
                "acrylic, {name}: the effect shows"
            );
        }
    }
    // Disabled (`acrylicEnabled == 0`): the plain finish of the blurred picture.
    let off = layouts::AcrylicParams {
        acrylic_enabled: 0,
        ..base
    };
    let run = glass_run(
        "blur/acrylicfinish.frag",
        (w, h),
        &off,
        &texture,
        Some(&sharp_texture),
    );
    let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, 1.0)).collect();
    assert_image(&gpu.render(&run).remove(0), &plain, "acrylic disabled");
}

// --- frostfinish.frag ---------------------------------------------------------------------------------------

fn frost_random(cell: V2) -> V2 {
    v2(hash(cell + v2(13.37, 71.91)), hash(cell + v2(83.17, 29.53)))
}

fn frost_warp(position: V2) -> V2 {
    let direction1 = v2(1.73, -1.21);
    let direction2 = v2(1.11, 1.87);
    let direction3 = v2(-2.19, 0.83);
    let mut warp = v2(
        (position.dot(direction1) + 0.7).sin(),
        (position.dot(direction2) + 1.9).cos(),
    );
    warp = warp
        + v2(
            (position.dot(direction3) + 2.8).cos(),
            (position.dot(direction1 - direction2) + 4.1).sin(),
        ) * 0.45;
    warp * 0.16
}

/// `frostCellular`: the offsets to the nearest and the second nearest feature point.
fn frost_cellular(position: V2) -> (V2, V2) {
    let base = position.map(f32::floor);
    let (mut nearest_distance, mut second_distance) = (1e10f32, 1e10f32);
    let (mut nearest, mut second) = (v2(0.0, 0.0), v2(0.0, 0.0));
    for y in -1..=1 {
        for x in -1..=1 {
            let cell = base + v2(x as f32, y as f32);
            let random = frost_random(cell);
            let center = cell + v2(mix(0.16, 0.84, random.x), mix(0.16, 0.84, random.y));
            let offset = position - center;
            let distance = offset.dot(offset);
            if distance < nearest_distance {
                second_distance = nearest_distance;
                second = nearest;
                nearest_distance = distance;
                nearest = offset;
            } else if distance < second_distance {
                second_distance = distance;
                second = offset;
            }
        }
    }
    (nearest, second)
}

/// The distance gap between the two nearest feature points (`boundary` of `frostGradient`) at `position`.
fn frost_boundary(position: V2) -> f32 {
    let warped = position + frost_warp(position);
    let (nearest, second) = frost_cellular(warped);
    second.length() - nearest.length()
}

/// `frostGradient` with `fwidth(boundary)` taken as the sum of the differences to the next pixel in x and in y
/// (`pixel` is the change of `position` per pixel, 1 / glassSize).
fn frost_gradient(position: V2, pixel: f32) -> V2 {
    let boundary_here = frost_boundary(position);
    let fwidth = (frost_boundary(position + v2(pixel, 0.0)) - boundary_here).abs()
        + (frost_boundary(position + v2(0.0, pixel)) - boundary_here).abs();
    let position = position + frost_warp(position);
    let (nearest, second) = frost_cellular(position);
    let boundary = second.length() - nearest.length();
    let seam_width = 0.028 + fwidth * 1.5;
    let seam = 1.0 - smoothstep(0.0, seam_width, boundary);
    let mut seam_direction = second - nearest;
    seam_direction = seam_direction / seam_direction.length().max(0.0001);
    let grain = v2(
        position.dot(v2(2.61, -1.43)).sin(),
        position.dot(v2(1.19, 2.37)).cos(),
    ) * 0.09;
    nearest * 0.34 + grain + seam_direction * (seam * 0.55)
}

/// The `glassPosition` that puts `position` at the centre of pixel (0, 0) for a `glassSize` of `size`.
fn glass_origin(position: V2, size: f32) -> [f32; 2] {
    [0.5 - position.x * size, 0.5 - position.y * size]
}

/// frostfinish.frag: the gradient of a warped cellular pattern (one feature point per cell, a seam along the
/// boundary between two cells) displaces and embosses the picture. The draws use a `glassSize` of 4096 so that
/// `fwidth` of the pattern stays below 0.001 (the seam's width is 0.028 plus 1.5 fwidth); one draw sits on a seam
/// (boundary about 0.012), one in a cell's interior (boundary above 0.3).
fn frost_embosses_with_cellular_seams() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (6u32, 6u32);
    let blurred = glass_blurred(w, h);
    let texture = gpu.texture_f16(w, h, &blurred);
    let img = Img::new(&blurred, w, h);
    let size = 4096.0f32;
    // The first position along a row that has the wanted boundary gap, away from other boundaries.
    let find = |wanted: std::ops::Range<f32>| -> V2 {
        (0..400_000)
            .map(|i| v2(0.3 + i as f32 * 0.000_37, 1.7))
            .find(|p| {
                // The whole 6 x 6 target must sit in the wanted range.
                [0.0f32, 6.0 / size].iter().all(|d| {
                    let b = frost_boundary(*p + v2(*d, *d));
                    wanted.contains(&b)
                })
            })
            .expect("a position with the wanted boundary gap")
    };
    let seam_at = find(0.009..0.014);
    let interior_at = find(0.3..2.0);
    for (name, at, refraction, roughness, brightness) in [
        ("on a seam", seam_at, 3.0f32, 1.0f32, 1.0f32),
        ("inside a cell", interior_at, 4.0, 0.7, 0.85),
    ] {
        let origin = glass_origin(at, size);
        let params = layouts::GlassParams {
            noise: 0.0,
            brightness,
            glass_refraction: refraction,
            glass_size: size,
            glass_roughness: roughness,
            glass_position: origin,
            ..Default::default()
        };
        let run = glass_run("blur/frostfinish.frag", (w, h), &params, &texture, None);
        let out = gpu.render(&run).remove(0);
        let what = format!("frost {name}");
        let compared = compare_image(&out, (w, h), &what, |x, y| {
            let frag = centre(x, y);
            let position = v2((frag[0] - origin[0]) / size, (frag[1] - origin[1]) / size);
            let uv = v2(frag[0] / w as f32, frag[1] / h as f32);
            let gradient = frost_gradient(position, 1.0 / size);
            Some(glass_finish_model(
                &img,
                (w, h),
                uv,
                gradient,
                refraction,
                roughness,
                brightness,
            ))
        });
        assert_eq!(compared, 36);
        let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, brightness)).collect();
        assert!(
            max_difference(&out, &plain) > 0.02,
            "{what}: the effect shows"
        );
    }
}

// --- prismfinish.frag ---------------------------------------------------------------------------------------

fn triangle_wave(phase: f32) -> f32 {
    1.0 - (fract(phase) * 2.0 - 1.0).abs()
}

fn distance_to_fold(phase: f32) -> f32 {
    let phase = fract(phase);
    phase.min(1.0 - phase).min((phase - 0.5).abs())
}

/// `prismSurface`: (normal, foldDistance, spectrumPhase).
fn prism_surface(position: V2) -> (V2, f32, f32) {
    let axis_a = v2(1.0, 0.0);
    let axis_b = v2(-0.5, 0.8660254);
    let axis_c = v2(-0.5, -0.8660254);
    let phase = v3(
        position.dot(axis_a),
        position.dot(axis_b),
        position.dot(axis_c),
    );
    let slope = v3(
        1.0 - 2.0 * step(0.5, fract(phase.x)),
        1.0 - 2.0 * step(0.5, fract(phase.y)),
        1.0 - 2.0 * step(0.5, fract(phase.z)),
    );
    let mut normal = (axis_a * slope.x + axis_b * slope.y + axis_c * slope.z) * 0.46;
    let cell = v2(phase.x.floor(), phase.y.floor());
    let variation = v2(hash(cell + v2(19.17, 73.41)), hash(cell + v2(61.83, 11.29))) - v2(0.5, 0.5);
    normal = normal + variation * 0.18;
    let fold =
        distance_to_fold(phase.x).min(distance_to_fold(phase.y).min(distance_to_fold(phase.z)));
    let height = triangle_wave(phase.x) + triangle_wave(phase.y) + triangle_wave(phase.z);
    let spectrum_phase = fract(height * 0.19 + hash(cell) * 0.24);
    (normal, fold, spectrum_phase)
}

/// The fold distance and the distance of every fract to the step in the slope (0, 0.5 and 1), for choosing the
/// draws' positions.
fn prism_margin(position: V2) -> f32 {
    let phases = [
        position.x,
        -0.5 * position.x + 0.8660254 * position.y,
        -0.5 * position.x - 0.8660254 * position.y,
    ];
    phases
        .iter()
        .map(|p| distance_to_fold(*p))
        .fold(f32::MAX, f32::min)
}

/// prismfinish.frag: a triangular lattice of facets (three families of stripes whose slope flips at the fold
/// lines) refracts the blurred picture with chromatic dispersion from the sharp one, tints the fold lines with a
/// spectrum and embosses. `glassSize` 8192 keeps `fwidth(foldDistance)` below the 0.001 floor of the edge's
/// antialiasing; one draw sits well inside a facet, one 0.0003 from a fold line (the edge's ramp, nearly full).
fn prism_refracts_facets() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (6u32, 6u32);
    let blurred = glass_blurred(w, h);
    let sharp = glass_sharp(w, h);
    let texture = gpu.texture_f16(w, h, &blurred);
    let sharp_texture = gpu.texture_f16(w, h, &sharp);
    let (img, sharp_img) = (Img::new(&blurred, w, h), Img::new(&sharp, w, h));
    let size = 8192.0f32;
    // Inside a facet: every phase at least 0.15 from a fold line.
    let facet = (0..100_000)
        .map(|i| {
            v2(
                2.0 + (i % 300) as f32 * 0.0137,
                1.0 + (i / 300) as f32 * 0.0111,
            )
        })
        .find(|p| prism_margin(*p) > 0.15)
        .expect("a position inside a facet");
    // On an edge: the x phase is 0.0003 above a fold at 0.5, the others at least 0.1 from a fold line.
    let edge = (0..100_000)
        .map(|i| v2(2.5003, 1.0 + i as f32 * 0.0007))
        .find(|p| {
            let others = [-0.5 * p.x + 0.8660254 * p.y, -0.5 * p.x - 0.8660254 * p.y];
            others.iter().all(|c| distance_to_fold(*c) > 0.1)
        })
        .expect("a position at a fold line");
    for (name, at, refraction, roughness, brightness) in [
        ("inside a facet", facet, 4.0f32, 0.5f32, 1.0f32),
        ("at a fold line", edge, 5.0, 1.0, 0.9),
    ] {
        let origin = glass_origin(at, size);
        let params = layouts::GlassParams {
            noise: 0.0,
            brightness,
            glass_refraction: refraction,
            glass_size: size,
            glass_roughness: roughness,
            glass_position: origin,
            ..Default::default()
        };
        let run = glass_run(
            "blur/prismfinish.frag",
            (w, h),
            &params,
            &texture,
            Some(&sharp_texture),
        );
        let out = gpu.render(&run).remove(0);
        let what = format!("prism {name}");
        let mut edge_values = Vec::new();
        let compared = compare_image(&out, (w, h), &what, |x, y| {
            let frag = centre(x, y);
            let position = v2((frag[0] - origin[0]) / size, (frag[1] - origin[1]) / size);
            let uv = v2(frag[0] / w as f32, frag[1] / h as f32);
            let (normal, fold, spectrum_phase) = prism_surface(position);
            // fwidth(fold) from the next pixels; below the floor by construction of `size`.
            let fwidth = (prism_surface(position + v2(1.0 / size, 0.0)).1 - fold).abs()
                + (prism_surface(position + v2(0.0, 1.0 / size)).1 - fold).abs();
            assert!(fwidth < 0.001, "{what}: fwidth {fwidth}");
            let antialias = 0.001f32;
            let edge_factor = 1.0 - smoothstep(antialias * 0.65, antialias * 2.8, fold);
            edge_values.push(edge_factor);
            let normal = normal / normal.length().max(1.0);
            let uv_step = v2(normal.x / w as f32, normal.y / h as f32);
            let refraction_uv = uv_step * refraction;
            let half_texel = v2(0.5 / w as f32, 0.5 / h as f32);
            let maximum_uv = v2(1.0, 1.0) - half_texel;
            let center_uv = clamp2(uv + refraction_uv * 0.72, half_texel, maximum_uv);
            let dispersion = mix(0.12, 0.28, roughness);
            let red_uv = clamp2(
                center_uv + refraction_uv * dispersion,
                half_texel,
                maximum_uv,
            );
            let blue_uv = clamp2(
                center_uv - refraction_uv * dispersion,
                half_texel,
                maximum_uv,
            );
            let blurred_colour = img.sample(center_uv);
            let sharp_centre = sharp_img.sample(center_uv);
            let dispersed = v3(
                sharp_img.sample(red_uv)[0],
                sharp_centre[1],
                sharp_img.sample(blue_uv)[2],
            );
            let clarity = smoothstep(0.0, 6.0, refraction) * mix(0.24, 0.42, roughness);
            let mixed = mix3(rgb_of(blurred_colour), dispersed, clarity);
            let alpha = blurred_colour[3];
            let emboss = normal.dot(LIGHT);
            let highlight = edge_factor * roughness * (0.018 + 0.055 * emboss.max(0.0));
            let spectrum = v3(
                0.58 + 0.42 * (TAU * (spectrum_phase + 0.0)).cos(),
                0.58 + 0.42 * (TAU * (spectrum_phase + 0.333333)).cos(),
                0.58 + 0.42 * (TAU * (spectrum_phase + 0.666667)).cos(),
            );
            let mut colour = mixed * (1.0 + emboss * roughness * 0.1);
            colour = colour + spectrum * (highlight * alpha);
            Some(finish([colour.x, colour.y, colour.z, alpha], brightness))
        });
        assert_eq!(compared, 36);
        if name == "at a fold line" {
            assert!(
                edge_values.iter().all(|e| *e > 0.5),
                "{what}: edge: {edge_values:?}"
            );
            assert!(
                edge_values.iter().any(|e| *e < 0.99),
                "{what}: the edge ramp is in play: {edge_values:?}"
            );
        } else {
            assert!(
                edge_values.iter().all(|e| *e == 0.0),
                "{what}: no edge: {edge_values:?}"
            );
        }
        let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, brightness)).collect();
        assert!(
            max_difference(&out, &plain) > 0.02,
            "{what}: the effect shows"
        );
    }
}

// --- dropsfinish.frag ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
struct Wet {
    height: f32,
    clarity: f32,
}

const NO_DROP: Wet = Wet {
    height: 0.0,
    clarity: 0.0,
};

fn combine_drops(first: Wet, second: Wet) -> Wet {
    Wet {
        height: first.height.max(second.height),
        clarity: first.clarity.max(second.clarity),
    }
}

// The shader's literal 1.61803 is a rounded golden ratio, not the constant itself.
#[allow(clippy::approx_constant)]
fn drop_random(cell: V2, seed: f32) -> [f32; 4] {
    let key = cell + v2(seed, seed * 1.61803);
    [
        hash(key + v2(17.17, 91.73)),
        hash(key + v2(63.31, 11.89)),
        hash(key + v2(37.61, 53.47)),
        hash(key + v2(79.13, 41.27)),
    ]
}

fn spherical_cap(offset: V2) -> f32 {
    let distance_squared = offset.dot(offset);
    let edge = 1.0 - smoothstep(0.82, 1.0, distance_squared);
    (1.0 - distance_squared).max(0.0).sqrt() * edge
}

fn pulse(begin: f32, peak: f32, fade: f32, end: f32, value: f32) -> f32 {
    smoothstep(begin, peak, value) * (1.0 - smoothstep(fade, end, value))
}

fn smoother_step(begin: f32, end: f32, value: f32) -> f32 {
    let p = ((value - begin) / (end - begin).max(0.001)).clamp(0.0, 1.0);
    p * p * p * (p * (p * 6.0 - 15.0) + 10.0)
}

fn smoother_step_velocity(begin: f32, end: f32, value: f32) -> f32 {
    let p = ((value - begin) / (end - begin).max(0.001)).clamp(0.0, 1.0);
    let inverse = 1.0 - p;
    30.0 * p * p * inverse * inverse / (end - begin).max(0.001)
}

fn trail_center(offset: f32, center: f32, random: [f32; 4]) -> f32 {
    let result = center + (offset * mix(7.0, 12.0, random[2])).sin() * mix(0.018, 0.055, random[0]);
    result + (offset * 23.0).sin() * 0.009 * random[1]
}

const CELL_SIZE: V2 = V2 { x: 1.45, y: 3.2 };

fn static_rain_layer(position: V2, seed: f32, density: f32) -> Wet {
    let column = (position.x / CELL_SIZE.x).floor();
    let column_shift = hash(v2(column, seed + 9.71));
    let grid = position / CELL_SIZE + v2(0.0, column_shift);
    let cell = grid.map(f32::floor);
    let local = grid.map(fract);
    let r = drop_random(cell, seed);
    let presence = step(1.0 - density, r[3]);
    if presence <= 0.0 {
        return NO_DROP;
    }
    let center = v2(mix(0.22, 0.78, r[0]), mix(0.18, 0.38, r[1]));
    let radius = v2(mix(0.11, 0.17, r[2]), mix(0.075, 0.12, r[0]));

    let body_offset = local - center;
    let vertical = body_offset.y / radius.y;
    let taper = mix(1.05, 0.58, smoothstep(-0.75, 0.95, vertical));
    let body = spherical_cap(v2(body_offset.x / (radius.x * taper), vertical));

    let trail_start = center.y + radius.y * 0.55;
    let trail_length = mix(0.3, 0.52, r[1]).min(0.96 - trail_start);
    let trail_progress = (local.y - trail_start) / trail_length.max(0.001);
    let trail_window =
        smoothstep(0.0, 0.08, trail_progress) * (1.0 - smoothstep(0.82, 1.0, trail_progress));

    let trail_offset = (local.y - trail_start).max(0.0);
    let trail_x = trail_center(trail_offset, center.x, r);
    let trail_width = mix(
        radius.x * 0.3,
        radius.x * 0.12,
        trail_progress.clamp(0.0, 1.0),
    );
    let trail_distance = (local.x - trail_x).abs() / trail_width.max(0.001);
    let trail_profile = (1.0 - trail_distance * trail_distance).max(0.0).sqrt();
    let breakup = mix(
        0.45,
        1.0,
        smoothstep(-0.3, 0.25, ((local.y + r[2]) * 43.0).sin()),
    );
    let trail = trail_profile * trail_window * breakup * 0.24;

    let satellite_progress = mix(0.28, 0.7, r[2]);
    let satellite_y = trail_start + trail_length * satellite_progress;
    let satellite_offset = satellite_y - trail_start;
    let satellite_x = trail_center(satellite_offset, center.x, r);
    let satellite_radius = radius * mix(0.18, 0.3, r[1]);
    let satellite = spherical_cap((local - v2(satellite_x, satellite_y)) / satellite_radius) * 0.55;

    let height = body.max(trail.max(satellite));
    let clarity = (smoothstep(0.04, 0.34, body) * 0.72)
        .max((smoothstep(0.015, 0.2, trail) * 0.36).max(smoothstep(0.04, 0.35, satellite) * 0.5));
    Wet { height, clarity }
}

fn stick_slip_progress(phase: f32, r: [f32; 4]) -> f32 {
    let shift = (r[2] - 0.5) * 0.05;
    let mut progress = 0.0;
    progress += smoother_step(0.13 + shift, 0.28 + shift, phase) * 0.16;
    progress += smoother_step(0.41 - shift, 0.58 - shift, phase) * 0.29;
    progress += smoother_step(0.68 + shift, 0.91 + shift, phase) * 0.55;
    progress
}

fn slide_amount(phase: f32, r: [f32; 4]) -> f32 {
    let shift = (r[2] - 0.5) * 0.05;
    let mut velocity = smoother_step_velocity(0.13 + shift, 0.28 + shift, phase) * 0.16;
    velocity += smoother_step_velocity(0.41 - shift, 0.58 - shift, phase) * 0.29;
    velocity += smoother_step_velocity(0.68 + shift, 0.91 + shift, phase) * 0.55;
    (velocity / 4.6).clamp(0.0, 1.0)
}

fn drop_path(progress: f32, start: f32, r: [f32; 4]) -> f32 {
    let phase = r[3] * TAU;
    let wave = (progress * mix(4.0, 7.0, r[2]) + phase).sin() - phase.sin();
    let drift = (r[1] - 0.5) * 0.12 * progress;
    (start + drift + wave * mix(0.012, 0.035, r[0])).clamp(0.2, 0.8)
}

fn moving_drop(
    local: V2,
    cell: V2,
    seed: f32,
    density: f32,
    animation_time: f32,
    cycle_rate: f32,
) -> Wet {
    let r = drop_random(cell, seed);
    let presence = step(1.0 - density, r[3]);
    if presence <= 0.0 {
        return NO_DROP;
    }
    let phase_offset = hash(cell + v2(seed + 43.17, 71.53));
    let rate = (0.75 + (hash(cell + v2(seed + 81.31, 19.47)) * 3.0).floor() * 0.25) * cycle_rate;
    let phase = fract(animation_time * rate + phase_offset);
    let progress = stick_slip_progress(phase, r);
    let sliding = slide_amount(phase, r);

    let start_x = mix(0.23, 0.77, r[0]);
    let start_y = mix(0.45, 0.82, r[1]);
    let travel = mix(0.42, 0.82, r[2]);
    let center = v2(drop_path(progress, start_x, r), start_y - travel * progress);

    let landing = smoother_step(0.0, 0.035, phase);
    let impact = pulse(0.0, 0.014, 0.035, 0.075, phase);
    let drain = smoother_step(0.9, 0.975, phase);
    let body_life = landing * (1.0 - smoother_step(0.955, 0.985, phase));
    let scale = mix(0.58, 1.0, landing) * (1.0 + impact * 0.12) * mix(1.0, 0.28, drain);

    let base_radius = v2(mix(0.11, 0.17, r[2]), mix(0.075, 0.12, r[0]));
    let radius = base_radius * v2(mix(1.0, 0.82, sliding), mix(1.0, 1.24, sliding)) * scale;
    let body_offset = local - center;
    let vertical = body_offset.y / radius.y;
    let taper = mix(1.05, 0.58, smoothstep(-0.75, 0.95, vertical));
    let body = spherical_cap(v2(body_offset.x / (radius.x * taper), vertical))
        * body_life
        * mix(1.0, 0.42, drain);

    let historical = (start_y - local.y) / travel;
    let trail_window = smoothstep(-0.015, 0.015, historical)
        * (1.0 - smoothstep((progress - 0.015).max(0.0), progress + 0.015, historical));
    let trail_progress = historical.max(0.0).min(progress);
    let trail_x = drop_path(trail_progress, start_x, r);
    let along = (trail_progress / progress.max(0.001)).clamp(0.0, 1.0);
    let trail_width = mix(base_radius.x * 0.13, base_radius.x * 0.27, along);
    let trail_distance = (local.x - trail_x).abs() / trail_width.max(0.001);
    let trail_profile = (1.0 - trail_distance * trail_distance).max(0.0).sqrt();
    let trail_age = mix(0.35, 1.0, along);
    let breakup = mix(
        0.42,
        1.0,
        smoothstep(-0.35, 0.2, ((local.y + r[2]) * 47.0).sin()),
    );
    let trail_life =
        landing * (1.0 - smoother_step(0.965, 1.0, phase)) * smoother_step(0.025, 0.12, progress);
    let trail = trail_profile * trail_window * trail_age * breakup * trail_life * 0.24;

    let satellite_progress = progress * mix(0.28, 0.62, r[2]);
    let satellite_center = v2(
        drop_path(satellite_progress, start_x, r),
        start_y - travel * satellite_progress,
    );
    let satellite_radius = base_radius * mix(0.18, 0.29, r[1]);
    let satellite = spherical_cap((local - satellite_center) / satellite_radius) * trail_life * 0.5;

    let height = body.max(trail.max(satellite));
    let clarity = (smoothstep(0.04, 0.34, body) * 0.76)
        .max((smoothstep(0.015, 0.2, trail) * 0.42).max(smoothstep(0.04, 0.35, satellite) * 0.54));
    Wet { height, clarity }
}

fn moving_rain_layer(
    position: V2,
    seed: f32,
    density: f32,
    animation_time: f32,
    cycle_rate: f32,
) -> Wet {
    let column = (position.x / CELL_SIZE.x).floor();
    let column_shift = hash(v2(column, seed + 9.71));
    let grid = position / CELL_SIZE + v2(0.0, column_shift);
    let cell = grid.map(f32::floor);
    let local = grid.map(fract);
    let drop = moving_drop(local, cell, seed, density, animation_time, cycle_rate);
    let mut from_above = NO_DROP;
    if local.y > 0.4 {
        from_above = moving_drop(
            local - v2(0.0, 1.0),
            cell + v2(0.0, 1.0),
            seed,
            density,
            animation_time,
            cycle_rate,
        );
    }
    combine_drops(drop, from_above)
}

fn rain_layer(position: V2, seed: f32, density: f32, animation_time: f32, cycle_rate: f32) -> Wet {
    if animation_time <= 0.0 {
        return static_rain_layer(position, seed, density);
    }
    moving_rain_layer(position, seed, density, animation_time, cycle_rate)
}

fn bead_layer(position: V2, seed: f32, density: f32, animation_time: f32) -> Wet {
    let cell = position.map(f32::floor);
    let local = position.map(fract);
    let r = drop_random(cell, seed);
    let presence = step(1.0 - density, r[3]);
    if presence <= 0.0 {
        return NO_DROP;
    }
    let center = v2(mix(0.2, 0.8, r[0]), mix(0.2, 0.8, r[1]));
    let radius = mix(0.08, 0.19, r[2] * r[2]);
    let radii = v2(
        radius * mix(0.82, 1.08, r[0]),
        radius * mix(0.9, 1.22, r[1]),
    );
    let amplitude = mix(0.42, 0.78, r[2]);

    if animation_time <= 0.0 {
        let height = spherical_cap((local - center) / radii) * amplitude;
        return Wet {
            height,
            clarity: smoothstep(0.04, 0.36, height) * 0.46,
        };
    }

    let behavior = hash(cell + v2(seed + 57.91, 13.37));
    let persistent = step(0.48, behavior);
    let phase_offset = hash(cell + v2(seed + 23.73, 89.11));
    let rate = 0.75 + (hash(cell + v2(seed + 67.19, 31.43)) * 3.0).floor() * 0.25;
    let phase = fract(animation_time * rate + phase_offset);

    let landing = smoother_step(0.0, 0.03, phase);
    let impact = pulse(0.0, 0.012, 0.03, 0.07, phase) * (1.0 - persistent);
    let transient_life = landing * (1.0 - smoother_step(0.84, 1.0, phase));
    let life = mix(transient_life, 1.0, persistent);
    let mut transient_radius_scale = mix(0.48, 1.0, landing) * (1.0 + impact * 0.16);
    let edge_distance = center
        .x
        .min(1.0 - center.x)
        .min(center.y.min(1.0 - center.y));
    let maximum_radius = radii.x.max(radii.y);
    let persistent_radius_scale = (edge_distance / maximum_radius.max(0.001)).min(1.0);
    transient_radius_scale =
        transient_radius_scale.min(edge_distance / (maximum_radius * 1.7).max(0.001));
    let radius_scale = mix(transient_radius_scale, persistent_radius_scale, persistent);

    let normalized_offset = (local - center) / (radii * radius_scale.max(0.16));
    let body = spherical_cap(normalized_offset) * life;
    let ring_distance = (normalized_offset.length() - 1.4).abs();
    let ring = (1.0 - smoothstep(0.1, 0.26, ring_distance)) * impact * 0.08;

    let height = body.max(ring) * amplitude;
    let clarity = (smoothstep(0.04, 0.36, body * amplitude) * 0.48)
        .max(smoothstep(0.01, 0.06, ring * amplitude) * 0.16);
    Wet { height, clarity }
}

fn drops_surface(position: V2, time: f32) -> Wet {
    let large = rain_layer(position, 3.17, 0.55, time, 0.45);
    let mut small = rain_layer(position * 1.43 + v2(0.37, 1.91), 17.83, 0.35, time, 1.0);
    let beads = bead_layer(position * 1.75 + v2(4.13, 2.71), 31.41, 0.36, time);
    small.height *= 0.78;
    small.clarity *= 0.74;
    combine_drops(large, combine_drops(small, beads))
}

/// dropsfinish.frag's `main` up to `dropsFinish`: the surface at a pixel and the gradient that drives the
/// refraction. With `time > 0` the shader takes the heights one pixel to the right and one pixel up
/// (`position.y` runs against the pixel rows); without time it uses `dFdx` and `dFdy` of the height, which the
/// model takes as the same one-pixel differences (the two differ by the curvature of the surface over one pixel
/// of a 4096 pixel unit).
fn drops_surface_at(position: V2, time: f32, size: f32) -> (Wet, V2) {
    let surface = drops_surface(position, time);
    let step_x = drops_surface(position + v2(1.0 / size, 0.0), time).height - surface.height;
    let step_y = drops_surface(position - v2(0.0, 1.0 / size), time).height - surface.height;
    (surface, v2(step_x, step_y) * (size * 0.16))
}

/// The position of a drop pixel: ((fragment - dropsPosition).x, -(fragment - dropsPosition).y) / glassSize.
/// Whether `value` (a function of `hash`) comes out the same, to within `tolerance`, under every contraction of
/// the hash's dot product.
fn contraction_robust(tolerance: f32, value: impl Fn() -> Vec<f32>) -> bool {
    use std::sync::atomic::Ordering::Relaxed;
    HASH_CONTRACTION.store(0, Relaxed);
    let reference = value();
    let robust = (1..4).all(|variant| {
        HASH_CONTRACTION.store(variant, Relaxed);
        value()
            .iter()
            .zip(&reference)
            .all(|(a, b)| (a - b).abs() <= tolerance)
    });
    HASH_CONTRACTION.store(0, Relaxed);
    robust
}

fn drops_position_of(frag: [f32; 2], origin: [f32; 2], size: f32) -> V2 {
    v2((frag[0] - origin[0]) / size, -(frag[1] - origin[1]) / size)
}

/// dropsfinish.frag: rain drops and beads of water (animated with `time`, frozen without) whose surface
/// refracts, embosses and blends the sharp picture in by the drop's clarity. The cases sit on a drop's flank
/// (a clarity between a quarter and three quarters, a gradient that is not saturated) with `glassSize` 4096.
fn drops_refract_and_clarify() {
    let Some(gpu) = gpu() else { return };
    let (w, h) = (6u32, 6u32);
    let blurred = glass_blurred(w, h);
    let sharp = glass_sharp(w, h);
    let texture = gpu.texture_f16(w, h, &blurred);
    let sharp_texture = gpu.texture_f16(w, h, &sharp);
    let (img, sharp_img) = (Img::new(&blurred, w, h), Img::new(&sharp, w, h));
    let size = 4096.0f32;
    let target_extent = 6.0 / size;
    // A flank of a drop: clarity in the wanted range and a gradient of the wanted length, over the whole target
    // (the surface changes by far less than that across six pixels), and the same under every contraction of the
    // hash.
    let find = |time: f32, clarities: std::ops::Range<f32>, slopes: std::ops::Range<f32>| -> V2 {
        (0..3_000_000)
            .map(|i| {
                v2(
                    0.2 + (i % 1000) as f32 * 0.0123,
                    -0.2 - (i / 1000) as f32 * 0.0061,
                )
            })
            .filter(|p| clarities.contains(&drops_surface(*p, time).clarity))
            .find(|p| {
                let corners = [
                    v2(0.0, 0.0),
                    v2(target_extent, 0.0),
                    v2(0.0, -target_extent),
                    v2(target_extent, -target_extent),
                ];
                corners.iter().all(|d| {
                    let (surface, gradient) = drops_surface_at(*p + *d, time, size);
                    // Without time the shader takes `dFdx` and `dFdy`, which are the difference towards the next
                    // pixel for one pixel of a quad and the difference from the previous one for the other: the
                    // case needs a surface on which both agree.
                    let backward_x =
                        surface.height - drops_surface(*p + *d - v2(1.0 / size, 0.0), time).height;
                    let backward_y =
                        surface.height - drops_surface(*p + *d + v2(0.0, 1.0 / size), time).height;
                    let differences_agree = time > 0.0
                        || ((backward_x * size * 0.16 - gradient.x).abs() < 0.004
                            && (backward_y * size * 0.16 - gradient.y).abs() < 0.004);
                    differences_agree
                        && clarities.contains(&surface.clarity)
                        && slopes.contains(&gradient.length())
                        && contraction_robust(1e-3, || {
                            let (s, g) = drops_surface_at(*p + *d, time, size);
                            vec![s.height, s.clarity, g.x, g.y]
                        })
                })
            })
            .unwrap_or_else(|| panic!("a drop's flank at time {time} with clarity {clarities:?}"))
    };
    // (time, wanted clarity, refraction, roughness, brightness): any flank, and a big drop's body, whose clarity
    // exceeds what a trail, a satellite or a bead reaches (0.58) and so tests the body's own coefficient.
    for (time, wanted, refraction, roughness, brightness) in [
        (3.7f32, 0.25f32..0.75f32, 3.0f32, 1.0f32, 1.0f32),
        (0.0, 0.25..0.75, 2.0, 0.8, 0.9),
        (3.7, 0.58..0.75, 2.5, 0.6, 1.0),
        (0.0, 0.58..0.75, 3.5, 1.0, 0.8),
    ] {
        let slopes = if wanted.start > 0.5 {
            0.05..3.0
        } else {
            0.15..0.9
        };
        let at = find(time, wanted.clone(), slopes);
        // dropsPosition such that the pixel (0, 0) centre has position `at`.
        let origin = [0.5 - at.x * size, 0.5 + at.y * size];
        let params = layouts::GlassParams {
            noise: 0.0,
            brightness,
            glass_refraction: refraction,
            glass_size: size,
            glass_roughness: roughness,
            drops_position: origin,
            time,
            ..Default::default()
        };
        let run = glass_run(
            "blur/dropsfinish.frag",
            (w, h),
            &params,
            &texture,
            Some(&sharp_texture),
        );
        let out = gpu.render(&run).remove(0);
        let what = format!("drops (time {time}, clarity from {})", wanted.start);
        let mut clarities = Vec::new();
        let compared = compare_image(&out, (w, h), &what, |x, y| {
            let frag = centre(x, y);
            let position = drops_position_of(frag, origin, size);
            let uv = v2(frag[0] / w as f32, frag[1] / h as f32);
            let (surface, gradient) = drops_surface_at(position, time, size);
            clarities.push((surface.clarity, gradient.length()));
            let normal = gradient / gradient.length().max(1.0);
            let uv_step = v2(normal.x / w as f32, normal.y / h as f32);
            let displaced = clamp2(uv + uv_step * refraction, v2(0.0, 0.0), v2(1.0, 1.0));
            let (a, b) = (img.sample(displaced), sharp_img.sample(displaced));
            let mut colour: Pixel = std::array::from_fn(|i| mix(a[i], b[i], surface.clarity));
            let emboss = normal.dot(LIGHT);
            let scale = 1.0 + emboss * roughness * 0.12;
            colour[0] *= scale;
            colour[1] *= scale;
            colour[2] *= scale;
            Some(finish(colour, brightness))
        });
        assert_eq!(compared, 36);
        assert!(
            clarities
                .iter()
                .all(|(c, g)| *c > 0.1 && *c < 0.9 && *g > 0.05),
            "{what}: {clarities:?}"
        );
        let plain: Vec<Pixel> = blurred.iter().map(|t| finish(*t, brightness)).collect();
        assert!(
            max_difference(&out, &plain) > 0.02,
            "{what}: the effect shows"
        );
    }
}

fn main() {
    // SAFETY: first statement of main, no other thread exists yet.
    unsafe { use_lavapipe() };
    // The caches Mesa would keep in the home directory go below the target directory.
    // SAFETY: still the only thread.
    unsafe { isolate_caches(std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))) };
    run_cases(&[
        (
            "every_module_builds_a_pipeline",
            &every_module_builds_a_pipeline,
        ),
        (
            "passthru_draws_the_texture_upright",
            &passthru_draws_the_texture_upright,
        ),
        (
            "the_uv_rectangle_selects_part_of_the_texture",
            &the_uv_rectangle_selects_part_of_the_texture,
        ),
        (
            "the_projection_places_the_box",
            &the_projection_places_the_box,
        ),
        (
            "the_mesh_shader_draws_its_own_uvs",
            &the_mesh_shader_draws_its_own_uvs,
        ),
        ("quad_fills_and_rounds", &quad_fills_and_rounds),
        (
            "quad_mirror_has_a_second_attachment",
            &quad_mirror_has_a_second_attachment,
        ),
        ("rgbamatte_masks_with_red", &rgbamatte_masks_with_red),
        (
            "surface_scales_by_alpha_tints_and_discards",
            &surface_scales_by_alpha_tints_and_discards,
        ),
        ("surface_rounds_its_corners", &surface_rounds_its_corners),
        (
            "surface_blends_the_blurred_background",
            &surface_blends_the_blurred_background,
        ),
        (
            "surface_cm_reads_the_transfer_functions_from_the_block",
            &surface_cm_reads_the_transfer_functions_from_the_block,
        ),
        (
            "colour_managed_surfaces_match_the_reference",
            &colour_managed_surfaces_match_the_reference,
        ),
        (
            "the_icc_level_applies_the_lut",
            &the_icc_level_applies_the_lut,
        ),
        (
            "effect_finishes_convert_with_their_own_transfer_functions",
            &effect_finishes_convert_with_their_own_transfer_functions,
        ),
        (
            "shadow_cm_premultiplies_in_linear_light",
            &shadow_cm_premultiplies_in_linear_light,
        ),
        (
            "shadow_cm_converts_the_gradient_into_a_linear_target",
            &shadow_cm_converts_the_gradient_into_a_linear_target,
        ),
        (
            "inner_glow_converts_the_gradient_into_a_linear_target",
            &inner_glow_converts_the_gradient_into_a_linear_target,
        ),
        (
            "surface_motion_blur_averages_the_boxes",
            &surface_motion_blur_averages_the_boxes,
        ),
        (
            "blur1_vibrancy_boosts_saturation",
            &blur1_vibrancy_boosts_saturation,
        ),
        (
            "water_finish_follows_the_slope",
            &water_finish_follows_the_slope,
        ),
        ("border_draws_a_ring", &border_draws_a_ring),
        (
            "border_gradient_runs_along_its_angle",
            &border_gradient_runs_along_its_angle,
        ),
        (
            "shadow_fades_out_and_leaves_the_window_free",
            &shadow_fades_out_and_leaves_the_window_free,
        ),
        ("inner_glow_hugs_the_edge", &inner_glow_hugs_the_edge),
        (
            "blur_prepare_applies_contrast_and_brightness",
            &blur_prepare_applies_contrast_and_brightness,
        ),
        (
            "blur_passes_sample_the_kawase_taps",
            &blur_passes_sample_the_kawase_taps,
        ),
        (
            "blur_finish_dims_and_adds_bounded_noise",
            &blur_finish_dims_and_adds_bounded_noise,
        ),
        (
            "glitch_is_the_identity_at_rest",
            &glitch_is_the_identity_at_rest,
        ),
        (
            "drawn_surfaces_blend_premultiplied",
            &drawn_surfaces_blend_premultiplied,
        ),
        (
            "effect_finishes_are_neutral_without_effect",
            &effect_finishes_are_neutral_without_effect,
        ),
        (
            "ripple_displaces_along_the_ring",
            &ripple_displaces_along_the_ring,
        ),
        (
            "water_step_integrates_an_impulse",
            &water_step_integrates_an_impulse,
        ),
        ("fluid_init_places_particles", &fluid_init_places_particles),
        (
            "fluid_tracking_resample_copies_ids",
            &fluid_tracking_resample_copies_ids,
        ),
        (
            "the_fluid_jar_passes_run_in_sequence",
            &the_fluid_jar_passes_run_in_sequence,
        ),
        (
            "heat_shimmer_waves_the_picture",
            &heat_shimmer_waves_the_picture,
        ),
        (
            "aurora_tints_the_refracted_picture",
            &aurora_tints_the_refracted_picture,
        ),
        ("haze_applies_the_pearl_film", &haze_applies_the_pearl_film),
        ("acrylic_bulges_the_edge", &acrylic_bulges_the_edge),
        (
            "frost_embosses_with_cellular_seams",
            &frost_embosses_with_cellular_seams,
        ),
        ("prism_refracts_facets", &prism_refracts_facets),
        ("drops_refract_and_clarify", &drops_refract_and_clarify),
    ]);
}
