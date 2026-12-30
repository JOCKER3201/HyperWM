// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// EGL/GLES is replaced by hyperwm-vulkan (docs/FOUNDATION.md 4.8): the EGL
// display and context are the shared per-GPU `Context` of the DRM node, dmabufs
// import as `Texture` (the input attachment) and `Framebuffer` (the output
// attachment), and sync fds are sync_files of binary semaphores. Vulkan has no
// current context, so there is no context guard, GL texture type or procedure
// table.
// The GLSL programs are compiled ahead of time (`crates/backend/shaders`, `cargo
// xtask shaders`); one graphics pipeline per render-target format is created on
// first use, as dynamic rendering fixes the attachment format in the pipeline.
// There is no external-sampler shader: Vulkan samples every imported image the
// same way, so the `external` flag of a format only decides whether the renderer
// may draw into it.
// The formats come from Vulkan's DRM format modifier queries instead of
// eglQueryDmaBuf{Formats,Modifiers}EXT: a modifier is external when images with
// it can be sampled but not rendered to; DRM_FORMAT_MOD_INVALID (implicit)
// imports as linear.
// `read_buffer`'s format is a DRM fourcc (GL_RGBA is DRM_FORMAT_ABGR8888,
// GL_BGRA_EXT is DRM_FORMAT_ARGB8888); a read in another format than the buffer's
// renders through the blit pipeline into a framebuffer of the requested format.
// `BlitResult::sync_fd` is an owned fd: the caller owns the sync_file.
// The explicit fence of `wait_on_sync` is imported into a binary semaphore the
// next submission waits for.
// Log messages name Vulkan where an EGL renderer would name EGL or GLES.

//! The DRM backend's own renderer: copies (blits) buffers between GPUs and
//! clears new buffers, on Vulkan.

use std::cell::RefCell;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::rc::Rc;
use std::sync::Arc;

use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID,
    DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XBGR8888, DRM_FORMAT_XRGB8888, drm_get_device_name_from_fd2,
};
use hyperwm_utils::math::{CBox, Transform};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::os::FileDescriptor;
use hyperwm_utils::upcast;
use hyperwm_vulkan::context::LogLevel;
use hyperwm_vulkan::format::format_info;
use hyperwm_vulkan::{
    BinarySemaphore, CommandPool, Context, DmabufImport, DrmNode, Fence, Framebuffer, Texture, vk,
};

use crate::allocator::allocator::IAllocator;
use crate::allocator::vulkan::VulkanAllocator;
use crate::backend::backend::{Backend, BackendLogLevel};
use crate::backend::drm::math::{
    matrix_identity, matrix_multiply, matrix_projection, matrix_transform, matrix_translate,
    matrix_transpose, project_box,
};
use crate::backend::misc::GlFormat;
use crate::buffer::buffer::{BUFFER_CAPABILITY_DATAPTR, DmabufAttrs, IBuffer};
use crate::misc::attachment::IAttachment;
use crate::utils::format_utils::{drm_modifier_to_name, fourcc_to_name};
use crate::utils::shared::borrow_fd;

/// The SPIR-V of `VERT_SRC` and `FRAG_SRC` (built by `cargo xtask shaders`).
static VERT_SPV: &[u8] = include_bytes!("../../../shaders/spv/drm_blit.vert.spv");
static FRAG_SPV: &[u8] = include_bytes!("../../../shaders/spv/drm_blit.frag.spv");

/// `PIXEL_BUFFER_FORMAT` (GL_RGBA).
const PIXEL_BUFFER_FORMAT: u32 = DRM_FORMAT_ABGR8888;

/// The size of the `proj` push constant: a `mat3` is three `vec4` columns.
const PROJ_SIZE: u32 = 48;

thread_local! {
    /// `G_BACKEND`: where Vulkan's messages go (`vk_log`).
    static G_BACKEND: RefCell<Wp<Backend>> = RefCell::new(Wp::default());
}

fn vk_log_to_level(level: LogLevel) -> BackendLogLevel {
    match level {
        LogLevel::Error => BackendLogLevel::Error,
        LogLevel::Warning => BackendLogLevel::Warning,
        LogLevel::Info => BackendLogLevel::Debug,
        LogLevel::Debug => BackendLogLevel::Debug,
    }
}

/// Forwards a message of hyperwm-vulkan to `G_BACKEND` (only on the
/// thread that created the renderer).
fn vk_log(level: LogLevel, msg: &str) {
    let backend = G_BACKEND.with(|b| b.borrow().clone());
    if let Some(backend) = backend.try_pin() {
        backend.log(vk_log_to_level(level), &format!("[Vulkan] {}", msg));
    }
}

/// The modifier a dmabuf is imported with: DRM_FORMAT_MOD_INVALID (implicit) is linear for Vulkan.
fn import_modifier(modifier: u64) -> u64 {
    if modifier == DRM_FORMAT_MOD_INVALID {
        DRM_FORMAT_MOD_LINEAR
    } else {
        modifier
    }
}

/// The planes of `attrs` borrowed for an import; `None` when a plane has no fd.
fn import_planes<'a>(attrs: &DmabufAttrs) -> Option<Vec<(BorrowedFd<'a>, u32, u32)>> {
    let count = attrs.planes.clamp(0, 4) as usize;
    let mut planes = Vec::with_capacity(count);
    for i in 0..count {
        planes.push((borrow_fd(attrs.fds[i])?, attrs.offsets[i], attrs.strides[i]));
    }
    Some(planes)
}

/// The import description of `attrs` over `planes`.
fn dmabuf_import<'a>(
    attrs: &DmabufAttrs,
    planes: &'a [(BorrowedFd<'a>, u32, u32)],
) -> DmabufImport<'a> {
    DmabufImport {
        width: attrs.size.x as u32,
        height: attrs.size.y as u32,
        fourcc: attrs.format,
        modifier: import_modifier(attrs.modifier),
        planes,
    }
}

/// `create_egl_image` for sampling: a texture on the dmabuf.
fn texture_from_dmabuf(context: &Context, attrs: &DmabufAttrs) -> Result<Texture, String> {
    let planes = import_planes(attrs).ok_or_else(|| "the dmabuf has no fd".to_string())?;
    Texture::from_dmabuf(context, &dmabuf_import(attrs, &planes)).map_err(|e| e.to_string())
}

/// `create_egl_image` plus renderbuffer and FBO: a framebuffer on the dmabuf.
fn framebuffer_from_dmabuf(context: &Context, attrs: &DmabufAttrs) -> Result<Framebuffer, String> {
    let planes = import_planes(attrs).ok_or_else(|| "the dmabuf has no fd".to_string())?;
    Framebuffer::from_dmabuf(context, &dmabuf_import(attrs, &planes)).map_err(|e| e.to_string())
}

/// The blit matrix of `blit`: KMS uses flipped y, so the box
/// is projected with FLIPPED_180 on both sides. Returns the matrix transposed
/// (column-major, as uploaded with `glUniformMatrix3fv(.., GL_FALSE, ..)`).
pub fn blit_matrix(width: f64, height: f64) -> [f32; 9] {
    let mut render_box = CBox::new(0.0, 0.0, width, height);

    let mut mtx = [0.0f32; 9];
    let mut base = [0.0f32; 9];
    let mut monitor_proj = [0.0f32; 9];
    matrix_identity(&mut base);

    // KMS uses flipped y, we have to do FLIPPED_180
    matrix_translate(&mut base, (width / 2.0) as f32, (height / 2.0) as f32);
    matrix_transform(&mut base, Transform::Flipped180);
    matrix_translate(&mut base, (-width / 2.0) as f32, (-height / 2.0) as f32);

    project_box(&mut mtx, &mut render_box, Transform::Flipped180, 0.0, &base);

    matrix_projection(
        &mut monitor_proj,
        width as i32,
        height as i32,
        Transform::Flipped180,
    );

    let mut gl_mtx = [0.0f32; 9];
    matrix_multiply(&mut gl_mtx, &monitor_proj, &mtx);

    let untransposed = gl_mtx;
    matrix_transpose(&mut gl_mtx, &untransposed);
    gl_mtx
}

/// The blit result of the DRM renderer.
#[derive(Default)]
pub struct BlitResult {
    pub success: bool,
    pub sync_fd: Option<FileDescriptor>,
}

/// `DrmRendererBufferInputAttachment`: the texture of a source buffer.
pub struct DrmRendererBufferInputAttachment {
    /// `tex`: `None` when the image could not be created (`!tex->image`).
    pub tex: Mut<Option<Texture>>,
    pub intermediate_buf: Mut<Vec<u8>>,
    pub renderer: Wp<DrmRenderer>,
}

impl DrmRendererBufferInputAttachment {
    pub fn new(
        renderer: Wp<DrmRenderer>,
        tex: Option<Texture>,
        intermediate_buf: Vec<u8>,
    ) -> DrmRendererBufferInputAttachment {
        DrmRendererBufferInputAttachment {
            tex: Mut::new(tex),
            intermediate_buf: Mut::new(intermediate_buf),
            renderer,
        }
    }
}

impl Object for DrmRendererBufferInputAttachment {
    fn destructor(&self) {
        let Some(renderer) = self.renderer.try_pin().filter(|_| !self.renderer.expired()) else {
            return;
        };

        let backend = renderer.backend.get();
        crate::backend_trace! {
            backend.pin().log(
                BackendLogLevel::Trace,
                &format!("Vulkan (~CDRMRendererBufferInputAttachment): dropping tex {}", if self.tex.is_some() { 1 } else { -1 }),
            );
        }

        // the texture may still be sampled by the last blit; wait for it before the texture goes.
        renderer.wait_for_blit();
        let tex = self.tex.take();
        drop(tex);
    }
}
hyperwm_utils::impl_castable!(DrmRendererBufferInputAttachment: dyn IAttachment);
impl IAttachment for DrmRendererBufferInputAttachment {}

/// `DrmRendererBufferOutputAttachment`: the framebuffer of a destination
/// buffer (EGL image, renderbuffer and FBO).
pub struct DrmRendererBufferOutputAttachment {
    /// The image and render target of the buffer: `None` until imported.
    pub framebuffer: Mut<Option<Framebuffer>>,
    /// the texture `read_buffer` samples to convert the buffer into another format (glReadnPixels converts internally).
    pub read_texture: Mut<Option<Texture>>,
    /// the framebuffer `read_buffer` converts into, kept for the next read of the same format and size, so that
    /// a readback every frame (the CPU copy of a multi-GPU blit) allocates no memory each time.
    pub read_target: Mut<Option<Framebuffer>>,
    pub renderer: Wp<DrmRenderer>,
}

impl DrmRendererBufferOutputAttachment {
    pub fn new(
        renderer: Wp<DrmRenderer>,
        framebuffer: Option<Framebuffer>,
    ) -> DrmRendererBufferOutputAttachment {
        DrmRendererBufferOutputAttachment {
            framebuffer: Mut::new(framebuffer),
            read_texture: Mut::new(None),
            read_target: Mut::new(None),
            renderer,
        }
    }
}

impl Object for DrmRendererBufferOutputAttachment {
    fn destructor(&self) {
        let Some(renderer) = self.renderer.try_pin().filter(|_| !self.renderer.expired()) else {
            return;
        };

        let backend = renderer.backend.get();
        crate::backend_trace! {
            backend.pin().log(
                BackendLogLevel::Trace,
                &format!(
                    "Vulkan (~CDRMRendererBufferOutputAttachment): dropping framebuffer {}",
                    if self.framebuffer.is_some() { 1 } else { 0 }
                ),
            );
        }

        // the framebuffer may still be the target of the last blit; wait for it before the framebuffer goes.
        renderer.wait_for_blit();
        let read_target = self.read_target.take();
        drop(read_target);
        let read_texture = self.read_texture.take();
        drop(read_texture);
        let framebuffer = self.framebuffer.take();
        drop(framebuffer);
    }
}
hyperwm_utils::impl_castable!(DrmRendererBufferOutputAttachment: dyn IAttachment);
impl IAttachment for DrmRendererBufferOutputAttachment {}

/// `DrmRendererBufferCPUOnlyAttachment`: marks a destination this renderer
/// can't draw into; `blit()` goes straight to the CPU copy.
pub struct DrmRendererBufferCpuOnlyAttachment {
    pub renderer: Wp<DrmRenderer>,
}

impl DrmRendererBufferCpuOnlyAttachment {
    pub fn new(renderer: Wp<DrmRenderer>) -> DrmRendererBufferCpuOnlyAttachment {
        DrmRendererBufferCpuOnlyAttachment { renderer }
    }
}

impl Object for DrmRendererBufferCpuOnlyAttachment {}
hyperwm_utils::impl_castable!(DrmRendererBufferCpuOnlyAttachment: dyn IAttachment);
impl IAttachment for DrmRendererBufferCpuOnlyAttachment {}

/// The blit program of `DrmRenderer` (shader modules, layouts,
/// sampler) and its pipelines, one per render-target format.
pub(crate) struct DrmRendererShader {
    context: Context,
    vert: vk::ShaderModule,
    frag: vk::ShaderModule,
    set_layout: vk::DescriptorSetLayout,
    pipeline_layout: vk::PipelineLayout,
    descriptor_pool: vk::DescriptorPool,
    /// GL_NEAREST filtering, GL_CLAMP_TO_EDGE wrapping.
    sampler: vk::Sampler,
    pipelines: Mut<Vec<(vk::Format, vk::Pipeline)>>,
}

impl DrmRendererShader {
    /// Builds the program from `VERT_SRC` and `FRAG_SRC` plus the program's uniform and
    /// attribute locations (the descriptor set layout and push constants).
    fn new(context: &Context) -> hyperwm_vulkan::Result<DrmRendererShader> {
        let device = context.device();
        let mut s = DrmRendererShader {
            context: context.clone(),
            vert: vk::ShaderModule::null(),
            frag: vk::ShaderModule::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            pipeline_layout: vk::PipelineLayout::null(),
            descriptor_pool: vk::DescriptorPool::null(),
            sampler: vk::Sampler::null(),
            pipelines: Mut::new(Vec::new()),
        };
        s.vert = hyperwm_vulkan::shaders::create_module(
            context,
            &hyperwm_vulkan::shaders::words(VERT_SPV),
        )?;
        s.frag = hyperwm_vulkan::shaders::create_module(
            context,
            &hyperwm_vulkan::shaders::words(FRAG_SPV),
        )?;

        let bindings = [
            vk::DescriptorSetLayoutBinding::default()
                .binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            vk::DescriptorSetLayoutBinding::default()
                .binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        let set_info = vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings);
        // SAFETY: valid creation info for this device.
        s.set_layout = unsafe { device.create_descriptor_set_layout(&set_info, None)? };

        let set_layouts = [s.set_layout];
        let ranges = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::VERTEX)
            .offset(0)
            .size(PROJ_SIZE)];
        let layout_info = vk::PipelineLayoutCreateInfo::default()
            .set_layouts(&set_layouts)
            .push_constant_ranges(&ranges);
        // SAFETY: valid creation info; the set layout belongs to this device.
        s.pipeline_layout = unsafe { device.create_pipeline_layout(&layout_info, None)? };

        const SETS: u32 = 16;
        let sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLED_IMAGE,
                descriptor_count: SETS,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::SAMPLER,
                descriptor_count: SETS,
            },
        ];
        let pool_info = vk::DescriptorPoolCreateInfo::default()
            .flags(vk::DescriptorPoolCreateFlags::FREE_DESCRIPTOR_SET)
            .max_sets(SETS)
            .pool_sizes(&sizes);
        // SAFETY: valid creation info for this device.
        s.descriptor_pool = unsafe { device.create_descriptor_pool(&pool_info, None)? };

        let sampler_info = vk::SamplerCreateInfo::default()
            .mag_filter(vk::Filter::NEAREST)
            .min_filter(vk::Filter::NEAREST)
            .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
            .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
            .max_lod(0.0);
        // SAFETY: valid creation info for this device.
        s.sampler = unsafe { device.create_sampler(&sampler_info, None)? };

        Ok(s)
    }

    /// The pipeline that renders into images of `format`, created on first use.
    fn pipeline_for(&self, format: vk::Format) -> hyperwm_vulkan::Result<vk::Pipeline> {
        if let Some((_, pipeline)) = self
            .pipelines
            .with(|p| p.iter().find(|(f, _)| *f == format).copied())
        {
            return Ok(pipeline);
        }

        let entry = c"main";
        let stages = [
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(self.vert)
                .name(entry),
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::FRAGMENT)
                .module(self.frag)
                .name(entry),
        ];
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default();
        // glDrawArrays(GL_TRIANGLE_STRIP, 0, 4)
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(vk::PrimitiveTopology::TRIANGLE_STRIP);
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
        // glDisable(GL_BLEND)
        let blend_attachments = [vk::PipelineColorBlendAttachmentState::default()
            .blend_enable(false)
            .color_write_mask(vk::ColorComponentFlags::RGBA)];
        let blend =
            vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_attachments);
        let dynamic_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic_states);
        let formats = [format];
        let mut rendering =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&formats);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport)
            .rasterization_state(&rasterization)
            .multisample_state(&multisample)
            .color_blend_state(&blend)
            .dynamic_state(&dynamic)
            .layout(self.pipeline_layout)
            .push_next(&mut rendering);
        // SAFETY: every referenced object belongs to this device; dynamic rendering is core in Vulkan 1.3.
        let pipelines = unsafe {
            self.context.device().create_graphics_pipelines(
                self.context.pipeline_cache(),
                &[info],
                None,
            )
        }
        .map_err(|(_, e)| hyperwm_vulkan::Error::from(e))?;
        let pipeline = pipelines[0];
        self.pipelines.push((format, pipeline));
        Ok(pipeline)
    }

    /// A descriptor set that samples `view` (GL_TEXTURE0).
    fn allocate_set(&self, view: vk::ImageView) -> hyperwm_vulkan::Result<vk::DescriptorSet> {
        let device = self.context.device();
        let layouts = [self.set_layout];
        let info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptor_pool)
            .set_layouts(&layouts);
        // SAFETY: the pool and layout belong to this device.
        let set = unsafe { device.allocate_descriptor_sets(&info)? }[0];
        let image_info = [vk::DescriptorImageInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
        let sampler_info = [vk::DescriptorImageInfo::default().sampler(self.sampler)];
        let writes = [
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(0)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&image_info),
            vk::WriteDescriptorSet::default()
                .dst_set(set)
                .dst_binding(1)
                .descriptor_type(vk::DescriptorType::SAMPLER)
                .image_info(&sampler_info),
        ];
        // SAFETY: the set was just allocated and is not in use.
        unsafe { device.update_descriptor_sets(&writes, &[]) };
        Ok(set)
    }

    fn free_set(&self, set: vk::DescriptorSet) {
        // SAFETY: the set came from this pool and its submission finished.
        let _ = unsafe {
            self.context
                .device()
                .free_descriptor_sets(self.descriptor_pool, &[set])
        };
    }

    /// Records the draw of `texture` into `framebuffer` (glClear with the
    /// renderer's colour, then the textured box).
    fn record_draw(
        &self,
        cmd: vk::CommandBuffer,
        set: vk::DescriptorSet,
        pipeline: vk::Pipeline,
        texture: &Texture,
        framebuffer: &Framebuffer,
        clear: [f32; 4],
        proj: &[f32; 9],
    ) {
        let device = self.context.device();
        let extent = framebuffer.extent();

        texture.record_acquire(cmd);
        framebuffer.begin_rendering(cmd, Some(clear));

        let viewports = [vk::Viewport {
            x: 0.0,
            y: 0.0,
            width: extent.width as f32,
            height: extent.height as f32,
            min_depth: 0.0,
            max_depth: 1.0,
        }];
        let scissors = [vk::Rect2D {
            offset: vk::Offset2D::default(),
            extent,
        }];
        // A mat3 in a push constant block: three columns of a vec3 padded to a vec4.
        let mut columns = [0.0f32; 12];
        for c in 0..3 {
            columns[c * 4..c * 4 + 3].copy_from_slice(&proj[c * 3..c * 3 + 3]);
        }
        let bytes: Vec<u8> = columns.iter().flat_map(|f| f.to_ne_bytes()).collect();

        // SAFETY: `cmd` is recording inside dynamic rendering of a framebuffer whose format the pipeline was made for; the set
        // and layout belong to this device.
        unsafe {
            device.cmd_set_viewport(cmd, 0, &viewports);
            device.cmd_set_scissor(cmd, 0, &scissors);
            device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::GRAPHICS, pipeline);
            device.cmd_bind_descriptor_sets(
                cmd,
                vk::PipelineBindPoint::GRAPHICS,
                self.pipeline_layout,
                0,
                &[set],
                &[],
            );
            device.cmd_push_constants(
                cmd,
                self.pipeline_layout,
                vk::ShaderStageFlags::VERTEX,
                0,
                &bytes,
            );
            device.cmd_draw(cmd, 4, 1, 0, 0);
        }

        framebuffer.end_rendering(cmd);
        texture.record_release(cmd);
    }
}

impl Drop for DrmRendererShader {
    fn drop(&mut self) {
        let device = self.context.device();
        // SAFETY: no submission using these objects is pending (the renderer retires its last blit first).
        unsafe {
            for (_, pipeline) in self.pipelines.take() {
                device.destroy_pipeline(pipeline, None);
            }
            device.destroy_sampler(self.sampler, None);
            device.destroy_descriptor_pool(self.descriptor_pool, None);
            device.destroy_pipeline_layout(self.pipeline_layout, None);
            device.destroy_descriptor_set_layout(self.set_layout, None);
            device.destroy_shader_module(self.frag, None);
            device.destroy_shader_module(self.vert, None);
        }
    }
}

/// `egl.lastBlitSync`: the last blit's submission and what it uses.
pub(crate) struct BlitSync {
    fence: Fence,
    cmd: vk::CommandBuffer,
    set: vk::DescriptorSet,
    /// The semaphores of `wait_on_sync` this submission waits for.
    waits: Vec<BinarySemaphore>,
    pool: Rc<CommandPool>,
    shader: Rc<DrmRendererShader>,
}

impl Drop for BlitSync {
    fn drop(&mut self) {
        // The command buffer, descriptor set and semaphores may only go once the submission finished.
        let _ = self.fence.wait(None);
        self.pool.free(&[self.cmd]);
        self.shader.free_set(self.set);
        self.waits.clear();
    }
}

/// The exts of the DRM renderer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DrmRendererExts {
    /// always true: any format can be read through the conversion pass.
    pub read_format_bgra: bool,
    /// `EXT_image_dma_buf_import`: dmabuf memory import.
    pub image_dma_buf_import: bool,
    /// always true: Vulkan lists the modifiers of every format (linear only without VK_EXT_image_drm_format_modifier).
    pub image_dma_buf_import_modifiers: bool,
}

/// The DRM renderer.
pub struct DrmRenderer {
    pub drm_fd: Mut<RawFd>,
    pub self_: Mut<Wp<DrmRenderer>>,
    /// The formats and modifiers the renderer can import (`formats`).
    pub formats: Mut<Vec<GlFormat>>,
    pub exts: Mut<DrmRendererExts>,
    pub(crate) backend: Mut<Wp<Backend>>,
    /// `egl.display` and `egl.context`.
    pub(crate) context: Mut<Option<Context>>,
    /// `shader`.
    pub(crate) shader: Mut<Option<Rc<DrmRendererShader>>>,
    pub(crate) command_pool: Mut<Option<Rc<CommandPool>>>,
    /// `egl.lastBlitSync`.
    pub(crate) last_blit_sync: Mut<Option<BlitSync>>,
    /// Fences of `wait_on_sync` the next submission waits for.
    pub(crate) pending_waits: Mut<Vec<BinarySemaphore>>,
    /// what a draw samples when the source has no image: GL samples texture 0 (incomplete) as (0, 0, 0, 1).
    pub(crate) incomplete_texture: Mut<Option<Rc<Texture>>>,
    pub(crate) has_modifiers: Mut<bool>,
}

impl Object for DrmRenderer {
    fn destructor(&self) {
        // The last blit finishes before the objects it uses are destroyed.
        let last = self.last_blit_sync.take();
        drop(last);
        let waits = self.pending_waits.take();
        drop(waits);
        let incomplete = self.incomplete_texture.take();
        drop(incomplete);
        let shader = self.shader.take();
        drop(shader);
        let pool = self.command_pool.take();
        drop(pool);
        let context = self.context.take();
        drop(context);
    }
}
hyperwm_utils::impl_castable!(DrmRenderer);

impl DrmRenderer {
    /// `DrmRenderer() = default`.
    fn new() -> DrmRenderer {
        DrmRenderer {
            drm_fd: Mut::new(-1),
            self_: Mut::new(Wp::default()),
            formats: Mut::new(Vec::new()),
            exts: Mut::new(DrmRendererExts::default()),
            backend: Mut::new(Wp::default()),
            context: Mut::new(None),
            shader: Mut::new(None),
            command_pool: Mut::new(None),
            last_blit_sync: Mut::new(None),
            pending_waits: Mut::new(Vec::new()),
            incomplete_texture: Mut::new(None),
            has_modifiers: Mut::new(false),
        }
    }

    fn log(&self, level: BackendLogLevel, msg: &str) {
        self.backend.pin().log(level, msg);
    }

    /// The Vulkan context (`egl.display`), if the renderer has one.
    pub fn context(&self) -> Option<Context> {
        self.context.get()
    }

    /// `get_mods_for_format`: the modifiers of `format` and whether each is
    /// external-only (can be sampled but not rendered to); `None` when the
    /// query fails.
    fn get_mods_for_format(&self, context: &Context, format: u32) -> Option<Vec<(u64, bool)>> {
        format_info(format)?;

        let sampled = context.format_modifiers(format, vk::ImageUsageFlags::SAMPLED);
        if sampled.is_empty() {
            return Some(Vec::new());
        }
        let renderable: Vec<u64> = context
            .format_modifiers(format, vk::ImageUsageFlags::COLOR_ATTACHMENT)
            .iter()
            .map(|m| m.modifier)
            .collect();

        let mut result: Vec<(u64, bool)> = Vec::with_capacity(sampled.len());

        let mut linear_is_external = false;
        for m in &sampled {
            let external = !renderable.contains(&m.modifier);
            if external && m.modifier == DRM_FORMAT_MOD_LINEAR {
                linear_is_external = true;
            }
            result.push((m.modifier, external));
        }

        // if the driver doesn't mark linear as external, add it. It's allowed unless the driver says otherwise. (e.g. nvidia)
        if !linear_is_external && !sampled.iter().any(|m| m.modifier == DRM_FORMAT_MOD_LINEAR) {
            result.push((DRM_FORMAT_MOD_LINEAR, true));
        }

        Some(result)
    }

    fn init_drm_formats(&self, context: &Context) -> bool {
        // eglQueryDmaBufFormatsEXT lists the formats the driver can import; here, the formats of the table with a modifier
        // that can be sampled.
        let formats: Vec<u32> = hyperwm_vulkan::format::formats()
            .iter()
            .map(|f| f.drm)
            .filter(|&f| {
                !context
                    .format_modifiers(f, vk::ImageUsageFlags::SAMPLED)
                    .is_empty()
            })
            .collect();

        if formats.is_empty() {
            self.log(BackendLogLevel::Error, "Vulkan: Failed to get formats");
            return false;
        }

        crate::backend_trace! {
            self.log(BackendLogLevel::Trace, "Vulkan: Supported formats:");
        }

        let mut dma_formats: Vec<GlFormat> = Vec::with_capacity(formats.len());

        for &fmt in &formats {
            let mut mods: Vec<(u64, bool)> = Vec::new();

            if self.exts.borrow().image_dma_buf_import_modifiers {
                let Some(ret) = self.get_mods_for_format(context, fmt) else {
                    continue;
                };

                mods = ret;
            }

            self.has_modifiers
                .set(self.has_modifiers.get() || !mods.is_empty());

            // Vulkan imports implicit modifiers as linear.
            mods.push((DRM_FORMAT_MOD_INVALID, true));

            for &(modifier, external) in &mods {
                dma_formats.push(GlFormat {
                    drm_format: fmt,
                    modifier,
                    external,
                });
            }

            crate::backend_trace! {
                self.log(BackendLogLevel::Trace, &format!("Vulkan: GPU Supports Format {} (0x{:x})", fourcc_to_name(fmt), fmt));
                for &(modifier, external) in &mods {
                    self.log(
                        BackendLogLevel::Trace,
                        &format!(
                            "Vulkan:  | {}with modifier 0x{:x}: {}",
                            if external { "external only " } else { "" },
                            modifier,
                            drm_modifier_to_name(modifier)
                        ),
                    );
                }
            }
        }

        crate::backend_trace! {
            self.log(BackendLogLevel::Trace, &format!("Vulkan: Found {} formats", dma_formats.len()));
        }

        if dma_formats.is_empty() {
            self.log(BackendLogLevel::Error, "Vulkan: No formats");
            return false;
        }

        self.formats.set(dma_formats);
        true
    }

    /// `load_eglapi`: routes hyperwm-vulkan's messages to the backend (the
    /// EGL_KHR_debug callback).
    fn load_vulkan_api(&self) {
        hyperwm_vulkan::context::set_log_handler(Some(Arc::new(vk_log)));
    }

    /// `init_context`: takes the device's context and logs what it is.
    fn init_context(&self, context: Context) {
        let pool = match CommandPool::new(&context, context.graphics_queue().family()) {
            Ok(pool) => pool,
            Err(e) => {
                self.log(
                    BackendLogLevel::Error,
                    &format!(
                        "CDRMRenderer: Can't create renderer, no command pool: {}",
                        e
                    ),
                );
                return;
            }
        };

        let gpu_name = borrow_fd(self.drm_fd.get())
            .and_then(|fd| drm_get_device_name_from_fd2(fd).ok())
            .unwrap_or_else(|| "unknown".to_string());

        let info = context.info().clone();
        let extensions = context.extensions();
        let mut names: Vec<&str> = Vec::new();
        for (enabled, name) in [
            (
                extensions.dmabuf,
                "VK_KHR_external_memory_fd VK_EXT_external_memory_dma_buf",
            ),
            (
                extensions.drm_format_modifier,
                "VK_EXT_image_drm_format_modifier",
            ),
            (
                extensions.queue_family_foreign,
                "VK_EXT_queue_family_foreign",
            ),
            (extensions.semaphore_sync_fd, "VK_KHR_external_semaphore_fd"),
            (extensions.physical_device_drm, "VK_EXT_physical_device_drm"),
            (
                extensions.external_memory_host,
                "VK_EXT_external_memory_host",
            ),
        ] {
            if enabled {
                names.push(name);
            }
        }
        let extension_list = names.join(" ");

        self.log(
            BackendLogLevel::Debug,
            &format!("Creating CDRMRenderer on gpu {}", gpu_name),
        );
        self.log(
            BackendLogLevel::Debug,
            &format!(
                "Using: Vulkan {}.{}.{}",
                vk::api_version_major(info.api_version),
                vk::api_version_minor(info.api_version),
                vk::api_version_patch(info.api_version)
            ),
        );
        self.log(
            BackendLogLevel::Debug,
            &format!("Vendor: 0x{:04x}", info.vendor_id),
        );
        self.log(BackendLogLevel::Debug, &format!("Renderer: {}", info.name));
        self.log(
            BackendLogLevel::Debug,
            &format!(
                "Supported context extensions: ({}) {}",
                extension_list.matches(' ').count(),
                extension_list
            ),
        );

        self.exts.set(DrmRendererExts {
            read_format_bgra: true,
            image_dma_buf_import: extensions.dmabuf,
            image_dma_buf_import_modifiers: true,
        });

        self.command_pool.set(Some(Rc::new(pool)));
        self.context.set(Some(context));
    }

    fn init_resources(&self) {
        let context = self.context.get().expect("initResources after initContext");

        if !self.exts.borrow().image_dma_buf_import || !self.init_drm_formats(&context) {
            self.log(
                BackendLogLevel::Error,
                "CDRMRenderer: initDRMFormats failed, dma-buf won't work",
            );
        }

        match DrmRendererShader::new(&context) {
            Ok(shader) => self.shader.set(Some(Rc::new(shader))),
            Err(e) => self.log(
                BackendLogLevel::Error,
                &format!("CDRMRenderer: texture shader failed: {}", e),
            ),
        }
    }

    /// `attempt(backend, drmFD)`: a renderer on the Vulkan device of `drm_fd`.
    pub fn attempt(backend: Sp<Backend>, drm_fd: RawFd) -> Sp<DrmRenderer> {
        let renderer = make_shared(DrmRenderer::new());
        renderer.drm_fd.set(drm_fd);
        renderer.backend.set(backend.downgrade());
        G_BACKEND.with(|b| *b.borrow_mut() = backend.downgrade());

        renderer.load_vulkan_api();

        // EXT_platform_device and eglDeviceFromDRMFD: the device is the one whose DRM node is the fd's (VK_EXT_physical_device_drm).
        let node = match borrow_fd(drm_fd).map(DrmNode::from_fd) {
            Some(Ok(node)) => node,
            _ => {
                backend.log(
                    BackendLogLevel::Error,
                    "CDRMRenderer(drm): Can't create renderer, no matching devices found",
                );
                return Sp::null();
            }
        };

        let context = match Context::for_drm_node(node) {
            Ok(context) => context,
            Err(e) => {
                backend.log(
                    BackendLogLevel::Error,
                    &format!(
                        "CDRMRenderer(drm): Can't create renderer, no matching devices found: {}",
                        e
                    ),
                );
                return Sp::null();
            }
        };

        backend.log(
            BackendLogLevel::Debug,
            &format!("CDRMRenderer(drm): Using device {}", context.info().name),
        );

        renderer.init_context(context);
        if renderer.context.is_none() {
            return Sp::null();
        }

        renderer.init_resources();

        renderer
    }

    /// `attempt(backend, allocator)`: a renderer on the allocator's device.
    pub fn attempt_allocator(
        backend: Sp<Backend>,
        allocator: Sp<dyn IAllocator>,
    ) -> Sp<DrmRenderer> {
        let renderer = make_shared(DrmRenderer::new());
        renderer.drm_fd.set(allocator.drm_fd());
        renderer.backend.set(backend.downgrade());
        G_BACKEND.with(|b| *b.borrow_mut() = backend.downgrade());

        renderer.load_vulkan_api();

        // KHR_platform_gbm and the GBM device: the Vulkan allocator's context is shared; other allocators are found by
        // the DRM node of their fd.
        let vulkan = hyperwm_utils::memory::dynamic_pointer_cast::<VulkanAllocator, _>(&allocator);
        let context = if vulkan.valid() {
            Ok(vulkan.context().clone())
        } else {
            match borrow_fd(allocator.drm_fd()).map(DrmNode::from_fd) {
                Some(Ok(node)) => Context::for_drm_node(node).map_err(|e| e.to_string()),
                Some(Err(e)) => Err(e.to_string()),
                None => Err("invalid drm fd".to_string()),
            }
        };

        let context = match context {
            Ok(context) => context,
            Err(e) => {
                backend.log(
                    BackendLogLevel::Error,
                    &format!(
                        "CDRMRenderer(gbm): Can't create renderer, no device for the allocator: {}",
                        e
                    ),
                );
                return Sp::null();
            }
        };

        renderer.init_context(context);
        if renderer.context.is_none() {
            return Sp::null();
        }

        renderer.init_resources();

        renderer
    }

    /// A texture on the buffer's dmabuf (`None`: no image).
    fn gl_tex(&self, buf: &Sp<dyn IBuffer>) -> Option<Texture> {
        let context = self.context.get()?;
        let dma = buf.dmabuf();

        let tex = match texture_from_dmabuf(&context, &dma) {
            Ok(tex) => tex,
            Err(e) => {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Vulkan (glTex): createEGLImage failed: {}", e),
                );
                return None;
            }
        };

        let external = self.formats.with(|f| {
            f.iter()
                .find(|fmt| fmt.drm_format == dma.format && fmt.modifier == dma.modifier)
                .map(|fmt| fmt.external)
        });
        if let Some(external) = external {
            self.log(
                BackendLogLevel::Debug,
                &format!(
                    "DrmRenderer::gl_tex: found format+mod, external = {}",
                    external
                ),
            );
        }

        Some(tex)
    }

    /// Submits the fences of `wait_on_sync` and waits for them, for work that
    /// does not go through a blit submission (the CPU paths and clears): GL
    /// orders every later command after eglWaitSyncKHR.
    fn flush_pending_waits(&self) {
        let waits = self.pending_waits.take();
        if waits.is_empty() {
            return;
        }
        let Some(context) = self.context.get() else {
            return;
        };
        let Ok(fence) = Fence::new(&context, false) else {
            return;
        };
        let infos: Vec<vk::SemaphoreSubmitInfo<'_>> = waits
            .iter()
            .map(|s| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(s.raw)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let submit = vk::SubmitInfo2::default().wait_semaphore_infos(&infos);
        if context
            .graphics_queue()
            .submit(&[submit], fence.raw)
            .is_ok()
        {
            let _ = fence.wait(None);
        }
        drop(infos);
        drop(waits);
    }

    /// `read_buffer`: reads `buf` back as `fourcc` rows of `stride` bytes (0: tightly packed).
    pub fn read_buffer(
        &self,
        buf: Sp<dyn IBuffer>,
        out: &mut [u8],
        fourcc: u32,
        stride: u32,
    ) -> bool {
        let Some(context) = self.context.get() else {
            return false;
        };

        let self_ = self.self_.get();
        let mut att = buf
            .buffer_base()
            .attachments
            .get::<DrmRendererBufferOutputAttachment>();
        if !att.valid() || att.renderer != self_ {
            att = make_shared(DrmRendererBufferOutputAttachment::new(self_.clone(), None));
            buf.buffer_base()
                .attachments
                .add(upcast!(att.clone(), dyn IAttachment));
        }

        let dma = buf.dmabuf();
        if att.framebuffer.is_none() {
            match framebuffer_from_dmabuf(&context, &dma) {
                Ok(fb) => att.framebuffer.set(Some(fb)),
                Err(e) => {
                    self.log(
                        BackendLogLevel::Error,
                        &format!("Vulkan (readBuffer): createEGLImage failed: {}", e),
                    );
                    return false;
                }
            }
        }

        self.flush_pending_waits();

        let Some(info) = format_info(fourcc) else {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Vulkan (readBuffer): unknown format {}",
                    fourcc_to_name(fourcc)
                ),
            );
            return false;
        };
        let stride = if stride != 0 {
            stride
        } else {
            dma.size.x as u32 * info.bytes_per_pixel
        };

        let same_format = att
            .framebuffer
            .with(|fb| fb.as_ref().is_some_and(|fb| fb.fourcc == fourcc));
        let result = if same_format {
            let fb = att.framebuffer.borrow(); // leaf
            fb.as_ref().map_or(Ok(()), |fb| {
                fb.read_pixels(stride, out).map_err(|e| e.to_string())
            })
        } else {
            self.read_converted(&context, &att, &dma, fourcc, stride, out)
        };

        if let Err(e) = result {
            // a failed read is reported (glReadnPixels only raises a GL error, which GLCALL logs under HYPERWM_BACKEND_TRACE).
            self.log(
                BackendLogLevel::Error,
                &format!("Vulkan (readBuffer): read failed: {}", e),
            );
            return false;
        }

        true
    }

    /// The conversion of `read_buffer`: samples the buffer into a framebuffer
    /// of `fourcc` and reads that back.
    fn read_converted(
        &self,
        context: &Context,
        att: &Sp<DrmRendererBufferOutputAttachment>,
        dma: &DmabufAttrs,
        fourcc: u32,
        stride: u32,
        out: &mut [u8],
    ) -> Result<(), String> {
        if att.read_texture.is_none() {
            att.read_texture
                .set(Some(texture_from_dmabuf(context, dma)?));
        }
        let shader = self.shader.get().ok_or_else(|| "no shader".to_string())?;
        let pool = self
            .command_pool
            .get()
            .ok_or_else(|| "no command pool".to_string())?;

        let (width, height) = (dma.size.x as u32, dma.size.y as u32);
        let reusable = att.read_target.borrow().as_ref().is_some_and(|target| {
            target.fourcc == fourcc
                && target.image.extent.width == width
                && target.image.extent.height == height
        });
        if !reusable {
            let fresh =
                Framebuffer::new(context, fourcc, width, height).map_err(|e| e.to_string())?;
            att.read_target.set(Some(fresh));
        }
        let target = att.read_target.borrow(); // leaf
        let target = target
            .as_ref()
            .ok_or_else(|| "no read target".to_string())?;
        let pipeline = shader
            .pipeline_for(target.image.format)
            .map_err(|e| e.to_string())?;
        let tex = att.read_texture.borrow(); // leaf
        let tex = tex.as_ref().ok_or_else(|| "no texture".to_string())?;
        let set = shader
            .allocate_set(tex.image.view)
            .map_err(|e| e.to_string())?;
        let proj = blit_matrix(dma.size.x, dma.size.y);

        let result = (|| -> hyperwm_vulkan::Result<()> {
            let cmd = pool.allocate()?;
            let fence = Fence::new(context, false)?;
            let device = context.device();
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            // SAFETY: a fresh command buffer of the renderer's pool.
            unsafe { device.begin_command_buffer(cmd, &begin)? };
            shader.record_draw(cmd, set, pipeline, tex, target, [0.0, 0.0, 0.0, 0.0], &proj);
            // SAFETY: the buffer is recording.
            unsafe { device.end_command_buffer(cmd)? };
            let submitted = target.submit(cmd, &[], fence.raw);
            if submitted.is_ok() {
                fence.wait(None)?;
            }
            pool.free(&[cmd]);
            submitted
        })();
        shader.free_set(set);
        result.map_err(|e| e.to_string())?;

        target.read_pixels(stride, out).map_err(|e| e.to_string())
    }

    /// `wait_on_sync`: the next submission waits for the explicit fence `fd`.
    fn wait_on_sync(&self, fd: RawFd) {
        crate::backend_trace! {
            self.log(BackendLogLevel::Trace, &format!("Vulkan (waitOnSync): attempting to wait on fd {}", fd));
        }

        let dup_fd: OwnedFd = match borrow_fd(fd).map(|fd| rustix::io::fcntl_dupfd_cloexec(fd, 0)) {
            Some(Ok(dup)) => dup,
            _ => {
                self.log(
                    BackendLogLevel::Trace,
                    "Vulkan (waitOnSync): failed to dup fd for wait",
                );
                return;
            }
        };

        let Some(context) = self.context.get() else {
            return;
        };

        let sync = BinarySemaphore::new(&context, false)
            .and_then(|sync| sync.import_sync_file(dup_fd).map(|()| sync));
        let sync = match sync {
            Ok(sync) => sync,
            Err(_) => {
                crate::backend_trace! {
                    self.log(BackendLogLevel::Trace, "Vulkan (waitOnSync): failed to create a semaphore for explicit");
                }
                return;
            }
        };

        // we got a sync, now we just tell vulkan to wait before sampling
        self.pending_waits.push(sync);
    }

    /// `clear_buffer`: clears a new buffer (called from the allocators).
    pub fn clear_buffer(&self, buf: &dyn IBuffer) {
        let dmabuf = buf.dmabuf();

        if !dmabuf.success {
            self.log(
                BackendLogLevel::Error,
                "Vulkan (clear): cannot clear a non-dmabuf",
            );
            return;
        }

        let Some(context) = self.context.get() else {
            return;
        };

        let fb = match framebuffer_from_dmabuf(&context, &dmabuf) {
            Ok(fb) => fb,
            Err(e) => {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Vulkan (clear): createEGLImage failed: {}", e),
                );
                return;
            }
        };

        crate::backend_trace! {
            self.log(BackendLogLevel::Trace, &format!("Vulkan (clear): framebuffer {:?}", fb.image.raw));
        }

        self.flush_pending_waits();

        if let Err(e) = fb.clear([0.0, 0.0, 0.0, 1.0]) {
            self.log(
                BackendLogLevel::Error,
                &format!("Vulkan (clear): clear failed: {}", e),
            );
        }
    }

    /// Waits for the last blit (`egl.lastBlitSync`) and releases what it used.
    pub fn wait_for_blit(&self) {
        let last = self.last_blit_sync.take();
        drop(last);
    }

    /// `blit`: copies `from` into `to`, waiting for `wait_fd` (-1: none) first.
    pub fn blit(
        &self,
        from: Sp<dyn IBuffer>,
        to: Sp<dyn IBuffer>,
        primary_renderer: Sp<DrmRenderer>,
        wait_fd: RawFd,
    ) -> BlitResult {
        if !from.valid() || !to.valid() {
            self.log(
                BackendLogLevel::Error,
                "Vulkan (blit): null source or destination buffer",
            );
            return BlitResult::default();
        }

        if from.dmabuf().size != to.dmabuf().size {
            self.log(
                BackendLogLevel::Error,
                "Vulkan (blit): buffer sizes mismatched",
            );
            return BlitResult::default();
        }

        if wait_fd >= 0 && !FileDescriptor::is_readable_fd(wait_fd) {
            // wait on a provided explicit fence
            self.wait_on_sync(wait_fd);
        }

        // firstly, get a texture from the from buffer
        // if it has an attachment, use that
        // both from and to have the same DRM renderer data attachment.
        // Those buffers always come from different swapchains, so it's OK.

        let self_ = self.self_.get();
        let mut from_tex: Sp<DrmRendererBufferInputAttachment> = Sp::null();
        let from_dma = from.dmabuf();
        let mut intermediate = false;
        {
            let mut attachment = from
                .buffer_base()
                .attachments
                .get::<DrmRendererBufferInputAttachment>();
            if attachment.valid() && attachment.renderer == self_ {
                crate::backend_trace! {
                    self.log(BackendLogLevel::Trace, "Vulkan (blit): From attachment found");
                }
                from_tex = attachment.clone();
                intermediate = !attachment.intermediate_buf.borrow().is_empty();
            }

            if (!from_tex.valid() || from_tex.tex.is_none()) && !intermediate {
                self.log(
                    BackendLogLevel::Debug,
                    "Vulkan (blit): No attachment in from, creating a new image",
                );

                attachment = make_shared(DrmRendererBufferInputAttachment::new(
                    self_.clone(),
                    self.gl_tex(&from),
                    Vec::new(),
                ));
                from.buffer_base()
                    .attachments
                    .add(upcast!(attachment.clone(), dyn IAttachment));

                if attachment.tex.is_none() && primary_renderer.valid() {
                    self.log(
                        BackendLogLevel::Debug,
                        "Vulkan (blit): Failed to create image from source buffer directly, allocating intermediate buffer",
                    );
                    // If the pixel buffer format changes, the below size calculation probably needs to as well.
                    attachment.intermediate_buf.set(vec![
                        0u8;
                        from_dma.size.x as usize
                            * from_dma.size.y as usize
                            * 4
                    ]);
                    intermediate = true;
                    // the GL_TEXTURE_2D texture of the intermediate buffer is created on its first upload.
                }

                from_tex = attachment;
            }

            if intermediate && primary_renderer.valid() {
                // Note: this might modify from's output attachment
                let mut buf = from_tex.intermediate_buf.take();
                primary_renderer.read_buffer(from.clone(), &mut buf, PIXEL_BUFFER_FORMAT, 0);
                from_tex.intermediate_buf.set(buf);
            }
        }

        crate::backend_trace! {
            self.log(
                BackendLogLevel::Trace,
                &format!(
                    "Vulkan (blit): fromTex image {}, intermediate {}",
                    if from_tex.tex.is_some() { "present" } else { "none" },
                    intermediate
                ),
            );
        }

        // then, get a framebuffer from our to buffer
        // if it has an attachment, use that

        let to_dma = to.dmabuf();

        let cpu_only = to
            .buffer_base()
            .attachments
            .get::<DrmRendererBufferCpuOnlyAttachment>();
        let mut dest_importable = !(cpu_only.valid() && cpu_only.renderer == self_)
            && self.verify_destination_dmabuf(&to_dma);
        let mut to_att: Sp<DrmRendererBufferOutputAttachment> = Sp::null();

        if dest_importable {
            let attachment = to
                .buffer_base()
                .attachments
                .get::<DrmRendererBufferOutputAttachment>();
            if attachment.valid()
                && attachment.renderer == self_
                && attachment.framebuffer.is_some()
            {
                crate::backend_trace! {
                    self.log(BackendLogLevel::Trace, "Vulkan (blit): To attachment found");
                }
                to_att = attachment;
            }

            if !to_att.valid() {
                self.log(
                    BackendLogLevel::Debug,
                    "Vulkan (blit): No attachment in to, creating a new image",
                );

                let imported = match self.context.get() {
                    Some(context) => framebuffer_from_dmabuf(&context, &to_dma),
                    None => Err("no context".to_string()),
                };
                match imported {
                    Err(e) => {
                        self.log(
                            BackendLogLevel::Debug,
                            &format!(
                                "Vulkan (blit): createEGLImage failed: {}, will try CPU fallback",
                                e
                            ),
                        );
                        dest_importable = false;
                    }
                    Ok(fb) => {
                        to_att = make_shared(DrmRendererBufferOutputAttachment::new(
                            self_.clone(),
                            Some(fb),
                        ));
                        to.buffer_base()
                            .attachments
                            .add(upcast!(to_att.clone(), dyn IAttachment));
                    }
                }
            }
        }

        if !dest_importable {
            return self.blit_cpu(
                &from,
                &to,
                &from_dma,
                &to_dma,
                &from_tex,
                intermediate,
                &cpu_only,
            );
        }

        // done, let's render the texture to the framebuffer
        crate::backend_trace! {
            self.log(BackendLogLevel::Trace, &format!("Vulkan (blit): box size {}", to_dma.size));
        }

        if intermediate {
            if let Err(e) = self.upload_intermediate(&from_tex, &from_dma) {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Vulkan (blit): intermediate upload failed: {}", e),
                );
                return BlitResult::default();
            }
        }

        let proj = blit_matrix(to_dma.size.x, to_dma.size.y);

        match self.draw_and_submit(&from_tex, &to_att, &proj) {
            Ok(explicit_fd) => {
                crate::backend_trace! {
                    self.log(
                        BackendLogLevel::Trace,
                        &format!(
                            "Vulkan (recreateBlitSync): success, new fence exported with fd {}",
                            explicit_fd.as_ref().map_or(-1, |fd| fd.as_raw_fd())
                        ),
                    );
                }
                // get an explicit sync fd for the secondary gpu.
                // when we pass buffers between gpus we should always use explicit sync,
                // as implicit is not guaranteed at all
                BlitResult {
                    success: true,
                    sync_fd: explicit_fd.map(FileDescriptor::from),
                }
            }
            Err(e) => {
                self.log(
                    BackendLogLevel::Error,
                    &format!("Vulkan (blit): rendering failed: {}", e),
                );
                BlitResult::default()
            }
        }
    }

    /// The CPU copy of `blit`, for destinations the renderer cannot draw into.
    #[allow(clippy::too_many_arguments)]
    fn blit_cpu(
        &self,
        from: &Sp<dyn IBuffer>,
        to: &Sp<dyn IBuffer>,
        from_dma: &DmabufAttrs,
        to_dma: &DmabufAttrs,
        from_tex: &Sp<DrmRendererBufferInputAttachment>,
        intermediate: bool,
        cpu_only: &Sp<DrmRendererBufferCpuOnlyAttachment>,
    ) -> BlitResult {
        let self_ = self.self_.get();

        if to.caps() & BUFFER_CAPABILITY_DATAPTR == 0 {
            self.log(
                BackendLogLevel::Error,
                "Vulkan (blit): destination cannot be imported and has no CPU mapping",
            );
            return BlitResult::default();
        }

        if !cpu_only.valid() || cpu_only.renderer != self_ {
            self.log(
                BackendLogLevel::Debug,
                "Vulkan (blit): destination not renderable, using CPU copy",
            );
            to.buffer_base().attachments.add(upcast!(
                make_shared(DrmRendererBufferCpuOnlyAttachment::new(self_.clone())),
                dyn IAttachment
            ));
        }

        let (dst, dst_fmt, dst_len) = to.begin_data_ptr(0);
        if dst.is_null() {
            self.log(
                BackendLogLevel::Error,
                "Vulkan (blit): destination beginDataPtr returned null",
            );
            return BlitResult::default();
        }
        // SAFETY: begin_data_ptr maps `dst_len` bytes at `dst` until end_data_ptr, which is called on every path below.
        let dst = unsafe { std::slice::from_raw_parts_mut(dst, dst_len) };

        let rgb = dst_fmt == DRM_FORMAT_XRGB8888 || dst_fmt == DRM_FORMAT_ARGB8888;
        let bgr = dst_fmt == DRM_FORMAT_XBGR8888 || dst_fmt == DRM_FORMAT_ABGR8888;
        if !rgb && !bgr {
            self.log(
                BackendLogLevel::Error,
                &format!(
                    "Vulkan (blit): destination format {} not supported for CPU fallback",
                    fourcc_to_name(dst_fmt)
                ),
            );
            to.end_data_ptr();
            return BlitResult::default();
        }

        let w = from_dma.size.x as usize;
        let h = from_dma.size.y as usize;
        let stride = to_dma.strides[0] as usize;
        let intermediate_len = from_tex.intermediate_buf.borrow().len();
        if w == 0
            || h == 0
            || !stride.is_multiple_of(4)
            || stride < w * 4
            || dst_len < stride * (h - 1) + w * 4
            || (intermediate && intermediate_len < w * h * 4)
        {
            self.log(
                BackendLogLevel::Error,
                "Vulkan (blit): buffer sizes invalid for CPU fallback",
            );
            to.end_data_ptr();
            return BlitResult::default();
        }

        let mut read_format = PIXEL_BUFFER_FORMAT;
        if intermediate {
            let buf = from_tex.intermediate_buf.borrow(); // leaf
            for y in 0..h {
                dst[y * stride..y * stride + w * 4]
                    .copy_from_slice(&buf[y * w * 4..(y + 1) * w * 4]);
            }
        } else {
            if rgb && self.exts.borrow().read_format_bgra {
                read_format = DRM_FORMAT_ARGB8888;
            }

            if !self.read_buffer(from.clone(), dst, read_format, stride as u32) {
                self.log(
                    BackendLogLevel::Error,
                    "Vulkan (blit): source readback failed for CPU fallback",
                );
                to.end_data_ptr();
                return BlitResult::default();
            }
        }

        if rgb && read_format == PIXEL_BUFFER_FORMAT {
            for y in 0..h {
                for x in 0..w {
                    let at = y * stride + x * 4;
                    let px = u32::from_ne_bytes([dst[at], dst[at + 1], dst[at + 2], dst[at + 3]]);
                    let swapped = (px & 0xFF00FF00) | ((px >> 16) & 0xFF) | ((px & 0xFF) << 16);
                    dst[at..at + 4].copy_from_slice(&swapped.to_ne_bytes());
                }
            }
        }

        to.end_data_ptr();
        BlitResult {
            success: true,
            sync_fd: None,
        }
    }

    /// The `glTexImage2D` of the intermediate buffer in `PIXEL_BUFFER_FORMAT`: uploads
    /// the intermediate buffer into the attachment's texture.
    fn upload_intermediate(
        &self,
        from_tex: &Sp<DrmRendererBufferInputAttachment>,
        from_dma: &DmabufAttrs,
    ) -> Result<(), String> {
        let context = self.context.get().ok_or_else(|| "no context".to_string())?;
        let (w, h) = (from_dma.size.x as u32, from_dma.size.y as u32);
        let buf = from_tex.intermediate_buf.borrow(); // leaf
        if from_tex.tex.is_none() {
            let tex = Texture::from_pixels(&context, PIXEL_BUFFER_FORMAT, w, h, w * 4, &buf)
                .map_err(|e| e.to_string())?;
            from_tex.tex.set(Some(tex));
            return Ok(());
        }
        let tex = from_tex.tex.borrow(); // leaf
        match tex.as_ref() {
            Some(tex) => tex
                .update_pixels(w * 4, &buf, &[(0, 0, w as i32, h as i32)])
                .map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    /// Records the draw of the source texture into the destination
    /// framebuffer, submits it and exports its explicit fence
    /// (`recreate_blit_sync`).
    fn draw_and_submit(
        &self,
        from_tex: &Sp<DrmRendererBufferInputAttachment>,
        to_att: &Sp<DrmRendererBufferOutputAttachment>,
        proj: &[f32; 9],
    ) -> Result<Option<OwnedFd>, String> {
        let context = self.context.get().ok_or_else(|| "no context".to_string())?;
        let shader = self
            .shader
            .get()
            .ok_or_else(|| "the texture shader is missing".to_string())?;
        let pool = self
            .command_pool
            .get()
            .ok_or_else(|| "no command pool".to_string())?;

        let tex_guard = from_tex.tex.borrow(); // leaf
        let incomplete: Rc<Texture>;
        let tex: &Texture = match tex_guard.as_ref() {
            Some(tex) => tex,
            None => {
                incomplete = self.incomplete_texture(&context)?;
                &incomplete
            }
        };
        let fb = to_att.framebuffer.borrow(); // leaf
        let fb = fb
            .as_ref()
            .ok_or_else(|| "the destination has no framebuffer".to_string())?;

        let pipeline = shader
            .pipeline_for(fb.image.format)
            .map_err(|e| e.to_string())?;
        let set = shader
            .allocate_set(tex.image.view)
            .map_err(|e| e.to_string())?;
        let recorded = (|| -> hyperwm_vulkan::Result<(vk::CommandBuffer, Fence)> {
            let cmd = pool.allocate()?;
            let fence = match Fence::new(&context, false) {
                Ok(fence) => fence,
                Err(e) => {
                    pool.free(&[cmd]);
                    return Err(e);
                }
            };
            let device = context.device();
            let begin = vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
            // SAFETY: a fresh command buffer of the renderer's pool.
            let begun = unsafe { device.begin_command_buffer(cmd, &begin) };
            if let Err(e) = begun {
                pool.free(&[cmd]);
                return Err(e.into());
            }
            shader.record_draw(cmd, set, pipeline, tex, fb, [0.77, 0.0, 0.74, 1.0], proj);
            // SAFETY: the buffer is recording.
            if let Err(e) = unsafe { device.end_command_buffer(cmd) } {
                pool.free(&[cmd]);
                return Err(e.into());
            }
            Ok((cmd, fence))
        })();
        let (cmd, fence) = match recorded {
            Ok(recorded) => recorded,
            Err(e) => {
                shader.free_set(set);
                return Err(e.to_string());
            }
        };

        // recreateBlitSync: cleanup last sync
        let last = self.last_blit_sync.take();
        drop(last);

        let waits = self.pending_waits.take();
        let wait_infos: Vec<vk::SemaphoreSubmitInfo<'_>> = waits
            .iter()
            .map(|s| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(s.raw)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        if let Err(e) = fb.submit(cmd, &wait_infos, fence.raw) {
            drop(wait_infos);
            pool.free(&[cmd]);
            shader.free_set(set);
            return Err(e.to_string());
        }
        drop(wait_infos);

        let explicit_fd = match fb.export_release_sync_file() {
            Ok(fd) => fd,
            Err(_) => {
                crate::backend_trace! {
                    self.log(BackendLogLevel::Trace, "Vulkan (recreateBlitSync): failed to dup the fence fd");
                }
                None
            }
        };

        self.last_blit_sync.set(Some(BlitSync {
            fence,
            cmd,
            set,
            waits,
            pool,
            shader,
        }));

        Ok(explicit_fd)
    }

    /// The opaque black 1x1 texture a draw samples when the source has no image.
    fn incomplete_texture(&self, context: &Context) -> Result<Rc<Texture>, String> {
        if let Some(texture) = self.incomplete_texture.get() {
            return Ok(texture);
        }
        let texture = Rc::new(
            Texture::from_pixels(context, PIXEL_BUFFER_FORMAT, 1, 1, 4, &[0, 0, 0, 0xFF])
                .map_err(|e| e.to_string())?,
        );
        self.incomplete_texture.set(Some(texture.clone()));
        Ok(texture)
    }

    fn verify_destination_dmabuf(&self, attrs: &DmabufAttrs) -> bool {
        let found = self.formats.with(|formats| {
            for fmt in formats {
                if fmt.drm_format != attrs.format {
                    continue;
                }

                if fmt.modifier != attrs.modifier {
                    continue;
                }

                // the modifier is compared with DRM_FORMAT_INVALID (0, the value of DRM_FORMAT_MOD_LINEAR)
                if fmt.modifier != DRM_FORMAT_INVALID as u64 && fmt.external {
                    return Some(false);
                }

                return Some(true);
            }
            None
        });

        match found {
            Some(true) => true,
            Some(false) => {
                self.log(
                    BackendLogLevel::Error,
                    "Vulkan (verifyDestinationDMABUF): FAIL, format is external-only",
                );
                false
            }
            None => {
                self.log(
                    BackendLogLevel::Error,
                    "Vulkan (verifyDestinationDMABUF): FAIL, format is unsupported by Vulkan",
                );
                false
            }
        }
    }
}
