// HyperWM (added for the renderer of
// fleet Picture and tools, unit render-vulkan): the pipeline, descriptor,
// sampler and uniform layer the renderer's uniform pipeline layout is built
// on (the Vulkan counterpart of GL programs, `glUseProgram`, texture units,
// `glTexParameteri` and loose uniforms).

//! Graphics pipelines for dynamic rendering, samplers, a ring of dynamic
//! uniform blocks and per-frame descriptor pools.
//!
//! Every pipeline made here has a dynamic viewport and scissor; pipelines
//! with a depth-stencil attachment also take the stencil test, operations,
//! masks and reference as dynamic state (core in Vulkan 1.3), so one pipeline
//! serves every stencil configuration GL's `glStencilFunc`/`glStencilOp`
//! produce.

use std::ffi::CStr;

use ash::vk;

use crate::context::Context;
use crate::error::{Error, Result};
use crate::image::Buffer;

/// The entry point of every shader module naga writes.
pub const ENTRY_POINT: &CStr = c"main";

/// Premultiplied "over" (`glBlendFunc(GL_ONE, GL_ONE_MINUS_SRC_ALPHA)` on
/// colour and alpha), writing every channel.
pub const PREMULTIPLIED_BLEND: vk::PipelineColorBlendAttachmentState =
    vk::PipelineColorBlendAttachmentState {
        blend_enable: vk::TRUE,
        src_color_blend_factor: vk::BlendFactor::ONE,
        dst_color_blend_factor: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        color_blend_op: vk::BlendOp::ADD,
        src_alpha_blend_factor: vk::BlendFactor::ONE,
        dst_alpha_blend_factor: vk::BlendFactor::ONE_MINUS_SRC_ALPHA,
        alpha_blend_op: vk::BlendOp::ADD,
        color_write_mask: vk::ColorComponentFlags::RGBA,
    };

/// Blending off, writing every channel (`glDisable(GL_BLEND)`).
pub const NO_BLEND: vk::PipelineColorBlendAttachmentState = vk::PipelineColorBlendAttachmentState {
    blend_enable: vk::FALSE,
    src_color_blend_factor: vk::BlendFactor::ONE,
    dst_color_blend_factor: vk::BlendFactor::ZERO,
    color_blend_op: vk::BlendOp::ADD,
    src_alpha_blend_factor: vk::BlendFactor::ONE,
    dst_alpha_blend_factor: vk::BlendFactor::ZERO,
    alpha_blend_op: vk::BlendOp::ADD,
    color_write_mask: vk::ColorComponentFlags::RGBA,
};

/// One vertex attribute of a [`VertexLayout`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VertexAttribute {
    pub location: u32,
    pub format: vk::Format,
    pub offset: u32,
}

/// A single interleaved vertex buffer at binding 0.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VertexLayout {
    pub stride: u32,
    pub attributes: Vec<VertexAttribute>,
}

/// How [`create_graphics_pipeline`] builds a pipeline.
#[derive(Clone, Debug)]
pub struct GraphicsPipelineDesc<'a> {
    pub vertex: vk::ShaderModule,
    pub fragment: vk::ShaderModule,
    pub layout: vk::PipelineLayout,
    /// The colour attachment formats, location 0 first.
    pub color_formats: &'a [vk::Format],
    /// The depth-stencil attachment format, `UNDEFINED` for none.
    pub depth_stencil_format: vk::Format,
    pub topology: vk::PrimitiveTopology,
    /// `None`: the vertex shader makes its vertices from `gl_VertexIndex`.
    pub vertex_layout: Option<&'a VertexLayout>,
    /// The blend state of each colour attachment (one per format).
    pub blends: &'a [vk::PipelineColorBlendAttachmentState],
}

/// Creates a graphics pipeline for dynamic rendering (no culling, one
/// sample, depth test and writes off; dynamic viewport and scissor, and the
/// dynamic stencil state when there is a depth-stencil attachment) in the
/// context's pipeline cache.
pub fn create_graphics_pipeline(
    context: &Context,
    desc: &GraphicsPipelineDesc<'_>,
) -> Result<vk::Pipeline> {
    let stages = [
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::VERTEX)
            .module(desc.vertex)
            .name(ENTRY_POINT),
        vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::FRAGMENT)
            .module(desc.fragment)
            .name(ENTRY_POINT),
    ];
    let bindings: Vec<vk::VertexInputBindingDescription> = desc
        .vertex_layout
        .map(|layout| {
            vec![vk::VertexInputBindingDescription {
                binding: 0,
                stride: layout.stride,
                input_rate: vk::VertexInputRate::VERTEX,
            }]
        })
        .unwrap_or_default();
    let attributes: Vec<vk::VertexInputAttributeDescription> = desc
        .vertex_layout
        .map(|layout| {
            layout
                .attributes
                .iter()
                .map(|a| vk::VertexInputAttributeDescription {
                    location: a.location,
                    binding: 0,
                    format: a.format,
                    offset: a.offset,
                })
                .collect()
        })
        .unwrap_or_default();
    let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
        .vertex_binding_descriptions(&bindings)
        .vertex_attribute_descriptions(&attributes);
    let input_assembly =
        vk::PipelineInputAssemblyStateCreateInfo::default().topology(desc.topology);
    let viewport = vk::PipelineViewportStateCreateInfo::default()
        .viewport_count(1)
        .scissor_count(1);
    let rasterization = vk::PipelineRasterizationStateCreateInfo::default()
        .polygon_mode(vk::PolygonMode::FILL)
        .cull_mode(vk::CullModeFlags::NONE)
        .front_face(vk::FrontFace::COUNTER_CLOCKWISE)
        .line_width(1.0);
    let multisample = vk::PipelineMultisampleStateCreateInfo::default()
        .rasterization_samples(vk::SampleCountFlags::TYPE_1);
    let has_stencil = desc.depth_stencil_format != vk::Format::UNDEFINED;
    let stencil_op = vk::StencilOpState {
        fail_op: vk::StencilOp::KEEP,
        pass_op: vk::StencilOp::KEEP,
        depth_fail_op: vk::StencilOp::KEEP,
        compare_op: vk::CompareOp::ALWAYS,
        compare_mask: 0xff,
        write_mask: 0xff,
        reference: 0,
    };
    let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default()
        .depth_test_enable(false)
        .depth_write_enable(false)
        .stencil_test_enable(false)
        .front(stencil_op)
        .back(stencil_op);
    if desc.blends.len() != desc.color_formats.len() {
        return Err(Error::Unsupported(format!(
            "{} blend states for {} colour attachments",
            desc.blends.len(),
            desc.color_formats.len()
        )));
    }
    let color_blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(desc.blends);
    let mut dynamic_states = vec![vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
    if has_stencil {
        dynamic_states.extend([
            vk::DynamicState::STENCIL_TEST_ENABLE,
            vk::DynamicState::STENCIL_OP,
            vk::DynamicState::STENCIL_COMPARE_MASK,
            vk::DynamicState::STENCIL_WRITE_MASK,
            vk::DynamicState::STENCIL_REFERENCE,
        ]);
    }
    let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
    let ds_format = if has_stencil {
        desc.depth_stencil_format
    } else {
        vk::Format::UNDEFINED
    };
    let stencil_format = if has_stencil
        && crate::image::format_aspects(ds_format).contains(vk::ImageAspectFlags::STENCIL)
    {
        ds_format
    } else {
        vk::Format::UNDEFINED
    };
    let depth_format = if has_stencil
        && crate::image::format_aspects(ds_format).contains(vk::ImageAspectFlags::DEPTH)
    {
        ds_format
    } else {
        vk::Format::UNDEFINED
    };
    let mut rendering = vk::PipelineRenderingCreateInfo::default()
        .color_attachment_formats(desc.color_formats)
        .depth_attachment_format(depth_format)
        .stencil_attachment_format(stencil_format);
    let mut info = vk::GraphicsPipelineCreateInfo::default()
        .stages(&stages)
        .vertex_input_state(&vertex_input)
        .input_assembly_state(&input_assembly)
        .viewport_state(&viewport)
        .rasterization_state(&rasterization)
        .multisample_state(&multisample)
        .color_blend_state(&color_blend)
        .dynamic_state(&dynamic)
        .layout(desc.layout)
        .push_next(&mut rendering);
    if has_stencil {
        info = info.depth_stencil_state(&depth_stencil);
    }
    // SAFETY: valid creation info; the modules and the layout belong to this
    // device and match each other (the caller's contract).
    let pipelines = unsafe {
        context
            .device()
            .create_graphics_pipelines(context.pipeline_cache(), &[info], None)
    };
    match pipelines {
        Ok(p) => Ok(p[0]),
        Err((_, e)) => Err(Error::from(e)),
    }
}

/// Records the stencil state of a pipeline made with a depth-stencil
/// attachment (`glEnable(GL_STENCIL_TEST)`, `glStencilFunc`, `glStencilOp`,
/// `glStencilMask` on both faces).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StencilState {
    pub enabled: bool,
    pub compare: vk::CompareOp,
    pub reference: u32,
    pub compare_mask: u32,
    pub write_mask: u32,
    pub fail: vk::StencilOp,
    pub depth_fail: vk::StencilOp,
    pub pass: vk::StencilOp,
}

impl Default for StencilState {
    /// GL's initial state: test off, `GL_ALWAYS`, reference 0, masks all
    /// ones, `GL_KEEP` everywhere.
    fn default() -> Self {
        StencilState {
            enabled: false,
            compare: vk::CompareOp::ALWAYS,
            reference: 0,
            compare_mask: 0xff,
            write_mask: 0xff,
            fail: vk::StencilOp::KEEP,
            depth_fail: vk::StencilOp::KEEP,
            pass: vk::StencilOp::KEEP,
        }
    }
}

/// Records `state` as the dynamic stencil state of the bound pipeline.
pub fn record_stencil_state(context: &Context, cmd: vk::CommandBuffer, state: &StencilState) {
    let device = context.device();
    let faces = vk::StencilFaceFlags::FRONT_AND_BACK;
    // SAFETY: the bound pipeline has the dynamic stencil state (made with a
    // depth-stencil attachment by create_graphics_pipeline).
    unsafe {
        device.cmd_set_stencil_test_enable(cmd, state.enabled);
        device.cmd_set_stencil_op(
            cmd,
            faces,
            state.fail,
            state.pass,
            state.depth_fail,
            state.compare,
        );
        device.cmd_set_stencil_compare_mask(cmd, faces, state.compare_mask);
        device.cmd_set_stencil_write_mask(cmd, faces, state.write_mask);
        device.cmd_set_stencil_reference(cmd, faces, state.reference);
    }
}

/// Filter and wrap modes of a sampler (`GL_TEXTURE_MAG_FILTER`,
/// `GL_TEXTURE_MIN_FILTER`, `GL_TEXTURE_WRAP_S/T/R`), with the levels it
/// may sample.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SamplerDesc {
    pub filter: vk::Filter,
    pub mipmap_mode: vk::SamplerMipmapMode,
    pub address_u: vk::SamplerAddressMode,
    pub address_v: vk::SamplerAddressMode,
    pub address_w: vk::SamplerAddressMode,
    /// The highest level sampled (0: the base level only).
    pub max_lod: u32,
}

impl Default for SamplerDesc {
    /// Linear, clamped to the edge, base level only (GL's `GL_LINEAR`,
    /// `GL_CLAMP_TO_EDGE`).
    fn default() -> Self {
        SamplerDesc {
            filter: vk::Filter::LINEAR,
            mipmap_mode: vk::SamplerMipmapMode::NEAREST,
            address_u: vk::SamplerAddressMode::CLAMP_TO_EDGE,
            address_v: vk::SamplerAddressMode::CLAMP_TO_EDGE,
            address_w: vk::SamplerAddressMode::CLAMP_TO_EDGE,
            max_lod: 0,
        }
    }
}

/// Creates a sampler as `desc` asks.
pub fn create_sampler(context: &Context, desc: &SamplerDesc) -> Result<vk::Sampler> {
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(desc.filter)
        .min_filter(desc.filter)
        .mipmap_mode(desc.mipmap_mode)
        .address_mode_u(desc.address_u)
        .address_mode_v(desc.address_v)
        .address_mode_w(desc.address_w)
        .min_lod(0.0)
        .max_lod(desc.max_lod as f32);
    // SAFETY: valid creation info for this device.
    Ok(unsafe { context.device().create_sampler(&info, None)? })
}

/// A host-visible buffer of uniform blocks addressed by dynamic offsets: the
/// renderer writes one block per draw and resets the ring when the GPU has
/// finished the frame that used it.
pub struct UniformRing {
    buffer: Buffer,
    alignment: u64,
    head: u64,
}

impl UniformRing {
    /// A ring of `size` bytes (rounded up to the device's dynamic uniform
    /// alignment).
    pub fn new(context: &Context, size: u64) -> Result<UniformRing> {
        let alignment = context.limits().min_uniform_buffer_offset_alignment.max(16);
        let size = size.div_ceil(alignment) * alignment;
        let buffer = Buffer::new(context, size, vk::BufferUsageFlags::UNIFORM_BUFFER, true)?;
        Ok(UniformRing {
            buffer,
            alignment,
            head: 0,
        })
    }

    /// The buffer (bound as a dynamic uniform buffer).
    pub fn buffer(&self) -> vk::Buffer {
        self.buffer.raw
    }

    /// The ring's size in bytes.
    pub fn size(&self) -> u64 {
        self.buffer.size
    }

    /// The alignment of every block.
    pub fn alignment(&self) -> u64 {
        self.alignment
    }

    /// Bytes in use.
    pub fn used(&self) -> u64 {
        self.head
    }

    /// Writes `data` (padded with zeroes to `range` bytes when `range` is
    /// larger) at the next aligned offset; `None` when the ring is full.
    pub fn push(&mut self, data: &[u8], range: u64) -> Option<u32> {
        let len = range.max(data.len() as u64).max(1);
        let offset = self.head.div_ceil(self.alignment) * self.alignment;
        let end = offset.checked_add(len)?;
        if end > self.buffer.size || offset > u64::from(u32::MAX) {
            return None;
        }
        self.buffer.write(offset, data);
        if (data.len() as u64) < len {
            let zeroes = vec![0u8; (len - data.len() as u64) as usize];
            self.buffer.write(offset + data.len() as u64, &zeroes);
        }
        self.head = end;
        Some(offset as u32)
    }

    /// Forgets every block (the GPU has finished with them).
    pub fn reset(&mut self) {
        self.head = 0;
    }
}

/// A descriptor pool that hands out sets until it is reset.
pub struct DescriptorPool {
    raw: vk::DescriptorPool,
    context: Context,
}

impl DescriptorPool {
    /// A pool of `max_sets` sets with room for `sizes`.
    pub fn new(
        context: &Context,
        max_sets: u32,
        sizes: &[vk::DescriptorPoolSize],
    ) -> Result<DescriptorPool> {
        let info = vk::DescriptorPoolCreateInfo::default()
            .max_sets(max_sets)
            .pool_sizes(sizes);
        // SAFETY: valid creation info for this device.
        let raw = unsafe { context.device().create_descriptor_pool(&info, None)? };
        Ok(DescriptorPool {
            raw,
            context: context.clone(),
        })
    }

    /// One set of `layout`; `None` when the pool is exhausted.
    pub fn allocate(&self, layout: vk::DescriptorSetLayout) -> Option<vk::DescriptorSet> {
        let layouts = [layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.raw)
            .set_layouts(&layouts);
        // SAFETY: the pool and the layout belong to this device; the pool is
        // externally synchronised by its owner.
        unsafe { self.context.device().allocate_descriptor_sets(&info) }
            .ok()
            .map(|sets| sets[0])
    }

    /// Frees every set (none may be in use by pending work).
    pub fn reset(&self) -> Result<()> {
        // SAFETY: no set of the pool is used by pending work (the caller's contract).
        unsafe {
            self.context
                .device()
                .reset_descriptor_pool(self.raw, vk::DescriptorPoolResetFlags::empty())?
        };
        Ok(())
    }

    /// The raw pool.
    pub fn raw(&self) -> vk::DescriptorPool {
        self.raw
    }
}

impl Drop for DescriptorPool {
    fn drop(&mut self) {
        // SAFETY: no set of the pool is used by pending work (the owner's contract).
        unsafe {
            self.context
                .device()
                .destroy_descriptor_pool(self.raw, None)
        };
    }
}

/// Creates a descriptor set layout from `bindings`.
pub fn create_descriptor_set_layout(
    context: &Context,
    bindings: &[vk::DescriptorSetLayoutBinding<'_>],
) -> Result<vk::DescriptorSetLayout> {
    let info = vk::DescriptorSetLayoutCreateInfo::default().bindings(bindings);
    // SAFETY: valid creation info for this device.
    Ok(unsafe { context.device().create_descriptor_set_layout(&info, None)? })
}

/// Creates a pipeline layout from set layouts and push constant ranges.
pub fn create_pipeline_layout(
    context: &Context,
    set_layouts: &[vk::DescriptorSetLayout],
    push_constants: &[vk::PushConstantRange],
) -> Result<vk::PipelineLayout> {
    let info = vk::PipelineLayoutCreateInfo::default()
        .set_layouts(set_layouts)
        .push_constant_ranges(push_constants);
    // SAFETY: valid creation info; the set layouts belong to this device.
    Ok(unsafe { context.device().create_pipeline_layout(&info, None)? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn premultiplied_blend_is_one_one_minus_src_alpha() {
        assert_eq!(
            PREMULTIPLIED_BLEND.src_color_blend_factor,
            vk::BlendFactor::ONE
        );
        assert_eq!(
            PREMULTIPLIED_BLEND.dst_color_blend_factor,
            vk::BlendFactor::ONE_MINUS_SRC_ALPHA
        );
        assert_eq!(NO_BLEND.blend_enable, vk::FALSE);
    }

    #[test]
    fn stencil_default_is_gl_initial_state() {
        let s = StencilState::default();
        assert!(!s.enabled);
        assert_eq!(s.compare, vk::CompareOp::ALWAYS);
        assert_eq!((s.reference, s.compare_mask, s.write_mask), (0, 0xff, 0xff));
    }
}
