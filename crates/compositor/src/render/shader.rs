// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md.
//
// `Shader` is the Vulkan pipeline of one fragment module and variant (render::shader_loader::ShaderVariant) on the uniform pipeline layout of render::vk::shader_layouts; the uniform values are the std140 blocks written per draw (`EffectDraw::params`), so there are no uniform locations or cached uniform values except the screen shader's block (render::screen_shader). `set_initial_time` and the time uniform are kept for effects that animate.
// `Shader::new` makes the module (from embedded or run-time SPIR-V; the error goes to the log, the screen shader's to the error overlay) and `Shader::pipeline` builds the pipeline of one target configuration on first use (Vulkan needs the attachment formats, the blend state and the colour mask in the pipeline).
// There is no vertex array: the quad comes from gl_VertexIndex in `tex.vert`, custom UVs are a push constant, meshes stream a vertex buffer per draw.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use hyperwm_vulkan::pipeline::{
    GraphicsPipelineDesc, NO_BLEND, PREMULTIPLIED_BLEND, VertexAttribute, VertexLayout,
};
use hyperwm_vulkan::{Context, vk};

use crate::log;
use crate::render::shader_loader::{TEX_MESH_VERTEX_MODULE, TEX_VERTEX_MODULE, spirv};

/// The vertex shader of a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VertexKind {
    /// `tex.vert`: a quad from `gl_VertexIndex` (triangle strip of 4).
    Quad,
    /// `tex_mesh.vert`: a triangle list of `pos`/`uv` vertices.
    Mesh,
}

/// Everything a pipeline of one fragment module depends on besides the
/// module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    pub vertex: VertexKind,
    /// The colour attachment formats (the second only with the mirror).
    pub colors: [vk::Format; 2],
    pub color_count: u8,
    /// Whether the program writes the second attachment (MIRROR variants);
    /// otherwise its write mask is empty.
    pub write_second: bool,
    /// The depth-stencil attachment format (`UNDEFINED`: none).
    pub ds: vk::Format,
    /// The blend.
    pub blend: bool,
    /// The color write (false: no colour writes, the stencil pass).
    pub color_write: bool,
}

/// On Vulkan: one fragment module and its pipelines.
pub struct Shader {
    /// The module's name (render::shader_loader::module_name).
    pub name: String,
    module: vk::ShaderModule,
    pipelines: RefCell<HashMap<(PipelineKey, vk::ShaderModule), vk::Pipeline>>,
    /// The initial time.
    initial_time: Cell<f32>,
    context: Context,
}

impl Shader {
    /// A program from SPIR-V words (a shader program).
    pub fn new(context: &Context, name: &str, words: &[u32]) -> hyperwm_vulkan::Result<Shader> {
        let module = hyperwm_vulkan::shaders::create_module(context, words)?;
        Ok(Shader {
            name: name.to_owned(),
            module,
            pipelines: RefCell::new(HashMap::new()),
            initial_time: Cell::new(0.0),
            context: context.clone(),
        })
    }

    /// The fragment module.
    pub fn module(&self) -> vk::ShaderModule {
        self.module
    }

    /// The pipeline of this program for `key` with `vertex` (made on first
    /// use); `None` when the driver refuses it (logged).
    pub fn pipeline(
        &self,
        key: &PipelineKey,
        vertex: vk::ShaderModule,
        layout: vk::PipelineLayout,
    ) -> Option<vk::Pipeline> {
        if let Some(&p) = self.pipelines.borrow().get(&(*key, vertex)) {
            return Some(p);
        }
        let mut blend = if key.blend {
            PREMULTIPLIED_BLEND
        } else {
            NO_BLEND
        };
        if !key.color_write {
            blend.color_write_mask = vk::ColorComponentFlags::empty();
        }
        let mesh_layout = VertexLayout {
            stride: 16,
            attributes: vec![
                VertexAttribute {
                    location: 0,
                    format: vk::Format::R32G32_SFLOAT,
                    offset: 0,
                },
                VertexAttribute {
                    location: 1,
                    format: vk::Format::R32G32_SFLOAT,
                    offset: 8,
                },
            ],
        };
        let colors = &key.colors[..key.color_count as usize];
        let (topology, vertex_layout) = match key.vertex {
            VertexKind::Quad => (vk::PrimitiveTopology::TRIANGLE_STRIP, None),
            VertexKind::Mesh => (vk::PrimitiveTopology::TRIANGLE_LIST, Some(&mesh_layout)),
        };
        // The second attachment of a non-MIRROR program keeps its contents
        // (GL leaves it undefined).
        let mut masked = blend;
        masked.blend_enable = vk::FALSE;
        masked.color_write_mask = vk::ColorComponentFlags::empty();
        let blends: Vec<vk::PipelineColorBlendAttachmentState> = (0..colors.len())
            .map(|i| {
                if i == 0 || key.write_second {
                    blend
                } else {
                    masked
                }
            })
            .collect();
        let desc = GraphicsPipelineDesc {
            vertex,
            fragment: self.module,
            layout,
            color_formats: colors,
            depth_stencil_format: key.ds,
            topology,
            vertex_layout,
            blends: &blends,
        };
        let pipeline = hyperwm_vulkan::pipeline::create_graphics_pipeline(&self.context, &desc);
        match pipeline {
            Ok(p) => {
                self.pipelines.borrow_mut().insert((*key, vertex), p);
                Some(p)
            }
            Err(e) => {
                log!(Err, "shader {}: pipeline failed: {}", self.name, e);
                None
            }
        }
    }

    pub fn initial_time(&self) -> f32 {
        self.initial_time.get()
    }

    /// Sets the initial time.
    pub fn set_initial_time(&self, time: f32) {
        self.initial_time.set(time);
    }

    /// The number of pipelines made (tests).
    pub fn pipeline_count(&self) -> usize {
        self.pipelines.borrow().len()
    }
}

impl Drop for Shader {
    /// Releases the resources.
    fn drop(&mut self) {
        let device = self.context.device();
        // SAFETY: a shader is dropped only after every frame that used its
        // pipelines finished (frames keep it alive).
        unsafe {
            for (_, p) in self.pipelines.get_mut().drain() {
                device.destroy_pipeline(p, None);
            }
            device.destroy_shader_module(self.module, None);
        }
    }
}

/// The vertex modules and the fragment programs made so far, by module name.
pub struct PreparedShaders {
    /// `TEXVERTSRC` (`tex.vert`).
    pub tex_vert: vk::ShaderModule,
    /// The mesh's vertex shader (`tex_mesh.vert`).
    pub tex_mesh_vert: vk::ShaderModule,
    /// The frag variants.
    pub frag_variants: RefCell<HashMap<String, std::rc::Rc<Shader>>>,
    context: Context,
}

impl PreparedShaders {
    /// The vertex modules from the embedded SPIR-V.
    pub fn new(context: &Context) -> hyperwm_vulkan::Result<PreparedShaders> {
        let load = |name: &str| -> hyperwm_vulkan::Result<vk::ShaderModule> {
            let bytes = spirv(name)
                .ok_or_else(|| hyperwm_vulkan::Error::Unsupported(format!("no module {name}")))?;
            hyperwm_vulkan::shaders::create_module(context, &hyperwm_vulkan::shaders::words(bytes))
        };
        let tex_vert = load(TEX_VERTEX_MODULE)?;
        let tex_mesh_vert = match load(TEX_MESH_VERTEX_MODULE) {
            Ok(m) => m,
            Err(e) => {
                // SAFETY: just created, unused.
                unsafe { context.device().destroy_shader_module(tex_vert, None) };
                return Err(e);
            }
        };
        Ok(PreparedShaders {
            tex_vert,
            tex_mesh_vert,
            frag_variants: RefCell::new(HashMap::new()),
            context: context.clone(),
        })
    }

    /// Prepared shaders from given vertex modules (tests with their own
    /// vertex shader).
    pub fn from_modules(
        context: &Context,
        tex_vert: vk::ShaderModule,
        tex_mesh_vert: vk::ShaderModule,
    ) -> PreparedShaders {
        PreparedShaders {
            tex_vert,
            tex_mesh_vert,
            frag_variants: RefCell::new(HashMap::new()),
            context: context.clone(),
        }
    }
}

impl Drop for PreparedShaders {
    fn drop(&mut self) {
        let device = self.context.device();
        // Programs go first (their pipelines reference the vertex modules
        // only at creation, but keep the order of creation reversed).
        let programs = std::mem::take(self.frag_variants.get_mut());
        drop(programs);
        // SAFETY: no pipeline is being created from them any more.
        unsafe {
            device.destroy_shader_module(self.tex_vert, None);
            if self.tex_mesh_vert != self.tex_vert {
                device.destroy_shader_module(self.tex_mesh_vert, None);
            }
        }
    }
}
