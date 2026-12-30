// HyperWM test (fleet Picture and tools, unit shaders; docs/PICTURE.md): the renderer's shader
// modules (crates/compositor/shaders/glsl, compiled by `cargo xtask shaders` to shaders/spv and embedded by build.rs).
// No Vulkan device is involved: the committed SPIR-V is parsed here (only what reflection needs) and compared with
// what the element renderer expects.
//
// Expected values come from docs/PICTURE.md section 4.2 (the pipeline layout and the module list), from
// common/layouts.glsl and cm/CM.glsl (std140's rules applied to the declared blocks, computed below), from
// the shader loader and the GLSL sources under shaders/glsl (which uniforms a program has), never from the
// compiled output itself.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use hyperwm_compositor::render::shader_loader::{
    ALL_FRAG_SHADERS, FragShader, SH_FEAT_CM, SH_FEAT_ICC, SH_FEAT_MIRROR, ShaderVariant,
    TEX_MESH_VERTEX_MODULE, TEX_VERTEX_MODULE, all_modules, embedded_modules, module_name, spirv,
};
use hyperwm_compositor::render::vk::shader_layouts as layouts;
use hyperwm_vulkan::cm::CmUniforms;

// ---------------------------------------------------------------------------------------------------------------
// SPIR-V: the little of a module that reflection needs.

const MAGIC: u32 = 0x0723_0203;
const OP_ENTRY_POINT: u32 = 15;
const OP_CAPABILITY: u32 = 17;
const OP_TYPE_INT: u32 = 21;
const OP_TYPE_FLOAT: u32 = 22;
const OP_TYPE_VECTOR: u32 = 23;
const OP_TYPE_IMAGE: u32 = 25;
const OP_TYPE_SAMPLER: u32 = 26;
const OP_TYPE_STRUCT: u32 = 30;
const OP_TYPE_POINTER: u32 = 32;
const OP_VARIABLE: u32 = 59;
const OP_DECORATE: u32 = 71;
const OP_MEMBER_DECORATE: u32 = 72;

const DECORATION_LOCATION: u32 = 30;
const DECORATION_BINDING: u32 = 33;
const DECORATION_DESCRIPTOR_SET: u32 = 34;
const DECORATION_OFFSET: u32 = 35;
const DECORATION_BUILTIN: u32 = 11;

const CLASS_UNIFORM_CONSTANT: u32 = 0;
const CLASS_INPUT: u32 = 1;
const CLASS_UNIFORM: u32 = 2;
const CLASS_OUTPUT: u32 = 3;
const CLASS_PUSH_CONSTANT: u32 = 9;

const MODEL_VERTEX: u32 = 0;
const MODEL_FRAGMENT: u32 = 4;

const CAPABILITY_SHADER: u32 = 1;
/// The capabilities Vulkan requires of every implementation (Matrix, Shader, InputAttachment, Sampled1D, Image1D,
/// SampledBuffer, ImageBuffer, ImageQuery, DerivativeControl; the Vulkan specification's table of SPIR-V
/// capabilities): a module may declare these and nothing else.
const CAPABILITIES_EVERY_DEVICE_HAS: [u32; 9] = [0, 1, 40, 43, 44, 46, 47, 50, 51];

#[derive(Clone, Debug)]
enum Ty {
    Int { signed: bool },
    Float,
    Vector { component: u32, count: u32 },
    Struct(Vec<u32>),
    Image { sampled_type: u32, dim: u32 },
    Sampler,
    Pointer { class: u32, pointee: u32 },
}

#[derive(Default)]
struct Spv {
    version: u32,
    bound: u32,
    capabilities: Vec<u32>,
    entry_points: Vec<(u32, String)>,
    types: HashMap<u32, Ty>,
    decorations: HashMap<u32, Vec<(u32, Vec<u32>)>>,
    member_offsets: HashMap<(u32, u32), u32>,
    variables: Vec<(u32, u32, u32)>, // (id, type id, storage class)
    max_id: u32,
}

fn parse_spirv(bytes: &[u8]) -> Result<Spv, String> {
    if !bytes.len().is_multiple_of(4) || bytes.len() < 20 {
        return Err(format!("{} bytes is no SPIR-V module", bytes.len()));
    }
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_le_bytes(*c))
        .collect();
    if words[0] != MAGIC {
        return Err(format!("bad magic {:#x}", words[0]));
    }
    let mut spv = Spv {
        version: words[1],
        bound: words[3],
        ..Spv::default()
    };
    if words[4] != 0 {
        return Err("reserved header word is not 0".into());
    }
    let mut at = 5;
    while at < words.len() {
        let count = (words[at] >> 16) as usize;
        let opcode = words[at] & 0xffff;
        if count == 0 || at + count > words.len() {
            return Err(format!("instruction at word {at} overruns the module"));
        }
        let ops = &words[at + 1..at + count];
        match opcode {
            OP_CAPABILITY => spv.capabilities.push(ops[0]),
            OP_ENTRY_POINT => {
                let name_bytes: Vec<u8> = ops[2..]
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .take_while(|b| *b != 0)
                    .collect();
                let name = String::from_utf8(name_bytes).map_err(|e| e.to_string())?;
                spv.entry_points.push((ops[0], name));
            }
            OP_TYPE_INT => {
                spv.types.insert(
                    ops[0],
                    Ty::Int {
                        signed: ops[2] == 1,
                    },
                );
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_TYPE_FLOAT => {
                spv.types.insert(ops[0], Ty::Float);
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_TYPE_VECTOR => {
                spv.types.insert(
                    ops[0],
                    Ty::Vector {
                        component: ops[1],
                        count: ops[2],
                    },
                );
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_TYPE_IMAGE => {
                spv.types.insert(
                    ops[0],
                    Ty::Image {
                        sampled_type: ops[1],
                        dim: ops[2],
                    },
                );
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_TYPE_SAMPLER => {
                spv.types.insert(ops[0], Ty::Sampler);
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_TYPE_STRUCT => {
                spv.types.insert(ops[0], Ty::Struct(ops[1..].to_vec()));
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_TYPE_POINTER => {
                spv.types.insert(
                    ops[0],
                    Ty::Pointer {
                        class: ops[1],
                        pointee: ops[2],
                    },
                );
                spv.max_id = spv.max_id.max(ops[0]);
            }
            OP_VARIABLE => {
                spv.variables.push((ops[1], ops[0], ops[2]));
                spv.max_id = spv.max_id.max(ops[1]);
            }
            OP_DECORATE => {
                spv.decorations
                    .entry(ops[0])
                    .or_default()
                    .push((ops[1], ops[2..].to_vec()));
            }
            OP_MEMBER_DECORATE if ops[2] == DECORATION_OFFSET => {
                spv.member_offsets.insert((ops[0], ops[1]), ops[3]);
            }
            _ => {}
        }
        at += count;
    }
    if spv.max_id >= spv.bound {
        return Err(format!(
            "id {} is not below the bound {}",
            spv.max_id, spv.bound
        ));
    }
    Ok(spv)
}

impl Spv {
    fn decoration(&self, id: u32, decoration: u32) -> Option<u32> {
        self.decorations
            .get(&id)?
            .iter()
            .find(|(d, _)| *d == decoration)
            .and_then(|(_, args)| args.first().copied())
    }

    fn has_decoration(&self, id: u32, decoration: u32) -> bool {
        self.decorations
            .get(&id)
            .is_some_and(|ds| ds.iter().any(|(d, _)| *d == decoration))
    }

    fn pointee(&self, type_id: u32) -> (u32, u32) {
        match self.types.get(&type_id) {
            Some(Ty::Pointer { class, pointee }) => (*class, *pointee),
            other => panic!("type {type_id} is {other:?}, not a pointer"),
        }
    }

    /// The member offsets of a block variable's struct (naga wraps the declared struct in a one-member `Block`
    /// struct).
    fn block_offsets(&self, struct_id: u32) -> Vec<u32> {
        let Some(Ty::Struct(members)) = self.types.get(&struct_id) else {
            panic!("{struct_id} is no struct");
        };
        let inner = match members.as_slice() {
            [only] if matches!(self.types.get(only), Some(Ty::Struct(_))) => *only,
            _ => struct_id,
        };
        let Some(Ty::Struct(members)) = self.types.get(&inner) else {
            unreachable!()
        };
        (0..members.len() as u32)
            .map(|i| {
                *self
                    .member_offsets
                    .get(&(inner, i))
                    .unwrap_or_else(|| panic!("member {i} of {inner} has no Offset"))
            })
            .collect()
    }
}

#[derive(Debug, PartialEq, Eq, Clone)]
enum Descriptor {
    UniformBuffer(Vec<u32>),
    Image { dim: u32, uint: bool },
    Sampler,
}

#[derive(Debug)]
struct Reflection {
    model: u32,
    /// (set, binding) to what is declared there.
    descriptors: BTreeMap<(u32, u32), Descriptor>,
    push: Option<Vec<u32>>,
    /// Stage inputs and outputs with a Location: (location, component count).
    inputs: BTreeMap<u32, u32>,
    outputs: BTreeMap<u32, u32>,
}

fn reflect(spv: &Spv) -> Reflection {
    assert_eq!(spv.entry_points.len(), 1, "one entry point");
    let mut r = Reflection {
        model: spv.entry_points[0].0,
        descriptors: BTreeMap::new(),
        push: None,
        inputs: BTreeMap::new(),
        outputs: BTreeMap::new(),
    };
    for &(id, type_id, class) in &spv.variables {
        let (_, pointee) = spv.pointee(type_id);
        match class {
            CLASS_UNIFORM => {
                let key = (
                    spv.decoration(id, DECORATION_DESCRIPTOR_SET)
                        .expect("a set"),
                    spv.decoration(id, DECORATION_BINDING).expect("a binding"),
                );
                let previous = r
                    .descriptors
                    .insert(key, Descriptor::UniformBuffer(spv.block_offsets(pointee)));
                assert!(previous.is_none(), "{key:?} declared twice");
            }
            CLASS_UNIFORM_CONSTANT => {
                let key = (
                    spv.decoration(id, DECORATION_DESCRIPTOR_SET)
                        .expect("a set"),
                    spv.decoration(id, DECORATION_BINDING).expect("a binding"),
                );
                let descriptor = match spv.types.get(&pointee) {
                    Some(Ty::Image { sampled_type, dim }) => Descriptor::Image {
                        dim: *dim,
                        uint: matches!(
                            spv.types.get(sampled_type),
                            Some(Ty::Int { signed: false })
                        ),
                    },
                    Some(Ty::Sampler) => Descriptor::Sampler,
                    other => panic!("{key:?} is {other:?}"),
                };
                let previous = r.descriptors.insert(key, descriptor);
                assert!(previous.is_none(), "{key:?} declared twice");
            }
            CLASS_PUSH_CONSTANT => {
                assert!(r.push.is_none(), "one push constant block");
                r.push = Some(spv.block_offsets(pointee));
            }
            CLASS_INPUT | CLASS_OUTPUT => {
                if spv.has_decoration(id, DECORATION_BUILTIN) {
                    continue;
                }
                let location = spv
                    .decoration(id, DECORATION_LOCATION)
                    .expect("a stage variable has a location");
                let count = match spv.types.get(&pointee) {
                    Some(Ty::Vector { count, .. }) => *count,
                    Some(Ty::Float | Ty::Int { .. }) => 1,
                    other => panic!("location {location} is {other:?}"),
                };
                let map = if class == CLASS_INPUT {
                    &mut r.inputs
                } else {
                    &mut r.outputs
                };
                assert!(
                    map.insert(location, count).is_none(),
                    "location {location} twice"
                );
            }
            _ => {}
        }
    }
    r
}

// ---------------------------------------------------------------------------------------------------------------
// GLSL declarations (layouts.glsl and CM.glsl) under std140.

struct GlslField {
    ty: String,
    name: String,
    array: Option<usize>,
}

fn strip_comment(line: &str) -> &str {
    line.split("//").next().unwrap_or("").trim()
}

fn glsl_defines(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let rest = strip_comment(line).strip_prefix("#define ")?;
            let (name, value) = rest.split_once(char::is_whitespace)?;
            Some((name.to_owned(), value.trim().to_owned()))
        })
        .collect()
}

/// The `uniform <Name> { ... }` blocks of a GLSL text: block name to fields.
fn glsl_blocks(text: &str) -> BTreeMap<String, Vec<GlslField>> {
    let defines = glsl_defines(text);
    let mut blocks = BTreeMap::new();
    let mut current: Option<(String, Vec<GlslField>)> = None;
    for line in text.lines() {
        let line = strip_comment(line);
        if let Some((name, fields)) = current.as_mut() {
            if line.starts_with('}') {
                blocks.insert(std::mem::take(name), std::mem::take(fields));
                current = None;
                continue;
            }
            let Some(decl) = line.strip_suffix(';') else {
                continue;
            };
            let (ty, rest) = decl.split_once(char::is_whitespace).expect("type and name");
            let rest = rest.trim();
            let (name, array) = match rest.split_once('[') {
                Some((name, size)) => {
                    let size = size.trim_end_matches(']').trim();
                    let size = defines.get(size).map(String::as_str).unwrap_or(size);
                    (name, Some(size.parse::<usize>().expect("array size")))
                }
                None => (rest, None),
            };
            fields.push(GlslField {
                ty: ty.to_owned(),
                name: name.to_owned(),
                array,
            });
        } else if line.starts_with("layout(") && line.contains(" uniform ") && line.ends_with('{') {
            let name = line
                .trim_end_matches('{')
                .trim()
                .rsplit(' ')
                .next()
                .expect("block name")
                .to_owned();
            current = Some((name, Vec::new()));
        }
    }
    blocks
}

/// std140 (size, alignment) of a scalar, vector or `mat3` type.
fn std140_type(ty: &str) -> (usize, usize) {
    match ty {
        "float" | "int" | "uint" => (4, 4),
        "vec2" | "ivec2" => (8, 8),
        "vec3" => (12, 16),
        "vec4" | "ivec4" => (16, 16),
        // Three vec4-aligned columns.
        "mat3" => (48, 16),
        other => panic!("no std140 rule for {other}"),
    }
}

/// The member offsets and the block size of declared fields under std140.
fn std140_layout(fields: &[GlslField]) -> (Vec<usize>, usize) {
    let mut offset: usize = 0;
    let mut offsets = Vec::new();
    for field in fields {
        let (size, align) = std140_type(&field.ty);
        let (size, align) = match field.array {
            // An array's stride is its element size rounded up to 16 (a vec4's 16), its alignment 16.
            Some(n) => (size.next_multiple_of(16) * n, 16),
            None => (size, align),
        };
        offset = offset.next_multiple_of(align);
        offsets.push(offset);
        offset += size;
    }
    (offsets, offset.next_multiple_of(16))
}

fn camel_to_snake(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        if c.is_ascii_uppercase() {
            let prev = if i > 0 { chars[i - 1] } else { 'A' };
            if prev.is_ascii_lowercase() || prev.is_ascii_digit() {
                out.push('_');
            }
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(*c);
        }
    }
    out
}

macro_rules! rust_blocks {
    ($($name:ident),* $(,)?) => {
        /// A Rust twin of a block: its fields with offsets and its size.
        fn rust_block(name: &str) -> Option<(&'static [(&'static str, usize)], usize)> {
            match name {
                $(stringify!($name) => Some((layouts::$name::FIELDS, std::mem::size_of::<layouts::$name>())),)*
                _ => None,
            }
        }
        const RUST_BLOCK_NAMES: &[&str] = &[$(stringify!($name)),*];
    };
}

rust_blocks!(
    TexPush,
    SurfaceParams,
    QuadParams,
    BorderParams,
    ShadowParams,
    GlowParams,
    Blur1Params,
    Blur2Params,
    BlurPrepareParams,
    BlurFinishParams,
    GlassParams,
    HazeParams,
    AcrylicParams,
    RippleParams,
    WaterStepParams,
    WaterFinishParams,
    FluidSimParams,
    FluidHistoryParams,
    FluidFinishParams,
    GlitchParams,
);

const LAYOUTS_GLSL: &str = include_str!("../shaders/glsl/common/layouts.glsl");
const CM_GLSL: &str = include_str!("../../vulkan/shaders/glsl/cm/CM.glsl");

/// The offsets (padding left out) a Rust twin declares.
fn rust_offsets(block: &str) -> Vec<usize> {
    rust_block(block)
        .unwrap_or_else(|| panic!("no Rust twin of {block}"))
        .0
        .iter()
        .filter(|(name, _)| !name.starts_with("_pad"))
        .map(|(_, offset)| *offset)
        .collect()
}

#[test]
fn every_glsl_block_has_a_rust_twin_with_the_same_fields_offsets_and_size() {
    let mut glsl = glsl_blocks(LAYOUTS_GLSL);
    assert_eq!(
        glsl.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        RUST_BLOCK_NAMES.iter().copied().collect::<BTreeSet<_>>(),
        "layouts.glsl and shader_layouts.rs declare the same blocks"
    );
    for (name, fields) in std::mem::take(&mut glsl) {
        let (rust_fields, rust_size) = rust_block(&name).expect("a twin");
        let (offsets, size) = std140_layout(&fields);
        let rust: Vec<(&str, usize)> = rust_fields
            .iter()
            .copied()
            .filter(|(field, _)| !field.starts_with("_pad"))
            .collect();
        assert_eq!(
            rust.iter()
                .map(|(n, _)| (*n).to_owned())
                .collect::<Vec<_>>(),
            fields
                .iter()
                .map(|f| camel_to_snake(&f.name))
                .collect::<Vec<_>>(),
            "{name}: field names, in order"
        );
        assert_eq!(
            rust.iter().map(|(_, o)| *o).collect::<Vec<_>>(),
            offsets,
            "{name}: offsets under std140"
        );
        // The twin's padding fills the block to the declared std140 size (the push constant block is not
        // padded to 16 by std430, but its 80 bytes already are).
        assert_eq!(rust_size, size, "{name}: size");
    }
}

#[test]
fn the_colour_management_block_follows_cm_glsl() {
    let blocks = glsl_blocks(CM_GLSL);
    let fields = &blocks["CmUniforms"];
    let (offsets, size) = std140_layout(fields);
    assert_eq!(size, CmUniforms::SIZE);
    let rust = [
        std::mem::offset_of!(CmUniforms, src_tf_range),
        std::mem::offset_of!(CmUniforms, dst_tf_range),
        std::mem::offset_of!(CmUniforms, src_ref_luminance),
        std::mem::offset_of!(CmUniforms, dst_ref_luminance),
        std::mem::offset_of!(CmUniforms, max_luminance),
        std::mem::offset_of!(CmUniforms, dst_max_luminance),
        std::mem::offset_of!(CmUniforms, tonemap_mode),
        std::mem::offset_of!(CmUniforms, sdr_saturation),
        std::mem::offset_of!(CmUniforms, sdr_brightness_multiplier),
        std::mem::offset_of!(CmUniforms, source_tf),
        std::mem::offset_of!(CmUniforms, target_tf),
        std::mem::offset_of!(CmUniforms, icc_lut_size),
        std::mem::offset_of!(CmUniforms, convert_matrix),
        std::mem::offset_of!(CmUniforms, target_primaries_xyz),
    ];
    assert_eq!(offsets, rust);
}

fn define_value(defines: &HashMap<String, String>, name: &str) -> i64 {
    let text = defines
        .get(name)
        .unwrap_or_else(|| panic!("{name} is not defined in layouts.glsl"));
    let text = text.trim_matches(|c| c == '(' || c == ')');
    match text.split_once("<<") {
        Some((a, b)) => a.trim().parse::<i64>().unwrap() << b.trim().parse::<i64>().unwrap(),
        None => text.parse().unwrap_or_else(|_| panic!("{name} = {text}")),
    }
}

#[test]
fn bindings_flags_and_array_sizes_follow_layouts_glsl() {
    let d = glsl_defines(LAYOUTS_GLSL);
    assert_eq!(define_value(&d, "DRAW_SET"), i64::from(layouts::DRAW_SET));
    assert_eq!(
        define_value(&d, "DRAW_PARAMS_BINDING"),
        i64::from(layouts::DRAW_PARAMS_BINDING)
    );
    assert_eq!(
        define_value(&d, "DRAW_TEX0_BINDING"),
        i64::from(layouts::DRAW_TEX0_BINDING)
    );
    assert_eq!(
        define_value(&d, "DRAW_TEX1_BINDING"),
        i64::from(layouts::DRAW_TEX1_BINDING)
    );
    assert_eq!(
        define_value(&d, "DRAW_TEX2_BINDING"),
        i64::from(layouts::DRAW_TEX2_BINDING)
    );
    assert_eq!(
        define_value(&d, "DRAW_TEX3_BINDING"),
        i64::from(layouts::DRAW_TEX3_BINDING)
    );
    assert_eq!(
        define_value(&d, "DRAW_SAMPLER_BINDING"),
        i64::from(layouts::DRAW_SAMPLER_BINDING)
    );
    assert_eq!(
        define_value(&d, "DRAW_AUX_SAMPLER_BINDING"),
        i64::from(layouts::DRAW_AUX_SAMPLER_BINDING)
    );
    for (name, rust) in [
        ("SURFACE_RGBA", layouts::SURFACE_RGBA),
        ("SURFACE_DISCARD_OPAQUE", layouts::SURFACE_DISCARD_OPAQUE),
        ("SURFACE_DISCARD_ALPHA", layouts::SURFACE_DISCARD_ALPHA),
        ("SURFACE_TINT", layouts::SURFACE_TINT),
        ("SURFACE_ROUNDING", layouts::SURFACE_ROUNDING),
        ("SURFACE_BLUR", layouts::SURFACE_BLUR),
        ("SURFACE_BLUR_MATTE", layouts::SURFACE_BLUR_MATTE),
        ("SURFACE_BLUR_ALPHA_MASK", layouts::SURFACE_BLUR_ALPHA_MASK),
        (
            "SURFACE_BLUR_PROPORTIONAL",
            layouts::SURFACE_BLUR_PROPORTIONAL,
        ),
        ("SURFACE_MOTION_BLUR", layouts::SURFACE_MOTION_BLUR),
        ("QUAD_ROUNDING", layouts::QUAD_ROUNDING),
    ] {
        assert_eq!(define_value(&d, name), i64::from(rust), "{name}");
    }
    assert_eq!(
        define_value(&d, "MAX_RIPPLE_IMPULSES"),
        layouts::MAX_RIPPLE_IMPULSES as i64
    );
    assert_eq!(
        define_value(&d, "MAX_WATER_IMPULSES"),
        layouts::MAX_WATER_IMPULSES as i64
    );
    // The colour-management set is the one cm/CM.glsl defaults to.
    let cm = glsl_defines(CM_GLSL);
    assert_eq!(define_value(&cm, "CM_SET"), i64::from(layouts::CM_SET));
    assert_eq!(
        define_value(&cm, "CM_BINDING"),
        i64::from(layouts::CM_UNIFORMS_BINDING)
    );
    assert_eq!(
        layouts::CM_ICC_LUT_BINDING,
        layouts::CM_UNIFORMS_BINDING + 1
    );
    assert_eq!(
        layouts::CM_ICC_SAMPLER_BINDING,
        layouts::CM_UNIFORMS_BINDING + 2
    );
}

// ---------------------------------------------------------------------------------------------------------------
// The modules.

fn shaders_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("shaders")
}

fn sources_below(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources_below(&path, base, out);
        } else {
            out.push(path.strip_prefix(base).unwrap().to_path_buf());
        }
    }
}

#[test]
fn the_modules_are_exactly_the_ones_the_loader_names() {
    let wanted: BTreeSet<String> = all_modules().into_iter().collect();
    // About 81: the two vertex shaders and 79 fragment modules (docs/PICTURE.md section 4.2).
    assert_eq!(
        wanted.len(),
        81,
        "the module list of docs/PICTURE.md section 4.2"
    );
    let embedded: BTreeSet<String> = embedded_modules().map(str::to_owned).collect();
    assert_eq!(
        embedded, wanted,
        "the embedded modules are the named ones: no more, no less"
    );
    for name in &wanted {
        assert!(spirv(name).is_some_and(|b| !b.is_empty()), "{name}");
    }
    // Every named module has its GLSL source, every stage source is a named module.
    let glsl = shaders_dir().join("glsl");
    let mut files = Vec::new();
    sources_below(&glsl, &glsl, &mut files);
    let stages: BTreeSet<String> = files
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "frag" || e == "vert"))
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    assert_eq!(stages, wanted, "the stage sources are the named modules");
    // And the committed SPIR-V has no file without a module name.
    let spv = shaders_dir().join("spv");
    let mut spv_files = Vec::new();
    sources_below(&spv, &spv, &mut spv_files);
    let spv_names: BTreeSet<String> = spv_files
        .iter()
        .map(|p| p.to_string_lossy().trim_end_matches(".spv").to_owned())
        .collect();
    assert_eq!(spv_names, wanted);
}

#[test]
fn the_variant_scheme_names_every_module_once() {
    // The 8 colour-management levels and MIRROR are the only compile-time variants (docs/PICTURE.md 4.2).
    let all: BTreeSet<String> = all_modules().into_iter().collect();
    let mut seen = BTreeSet::new();
    for frag in ALL_FRAG_SHADERS {
        let Some(base) = module_name(frag, &ShaderVariant::default()) else {
            assert_eq!(frag, FragShader::Ext, "only ext.frag has no module");
            continue;
        };
        assert!(all.contains(&base), "{base}");
        seen.insert(base);
        let mirror = module_name(
            frag,
            &ShaderVariant {
                features: SH_FEAT_MIRROR,
                ..ShaderVariant::default()
            },
        )
        .unwrap();
        assert!(all.contains(&mirror), "{mirror}");
        let icc = module_name(
            frag,
            &ShaderVariant {
                features: SH_FEAT_CM | SH_FEAT_ICC | SH_FEAT_MIRROR,
                ..ShaderVariant::default()
            },
        )
        .unwrap();
        assert!(all.contains(&icc), "{icc}");
    }
    assert!(all.contains(TEX_VERTEX_MODULE) && all.contains(TEX_MESH_VERTEX_MODULE));
}

/// What a module's descriptors must be, from common/layouts.glsl's table.
struct Expect {
    /// The draw's parameter block in set 1 binding 0.
    params: Option<&'static str>,
    /// Textures by binding: (binding, unsigned integer).
    textures: Vec<(u32, bool)>,
    samplers: Vec<u32>,
}

fn expect_of(name: &str) -> Expect {
    let e = |params: Option<&'static str>, textures: &[(u32, bool)], samplers: &[u32]| Expect {
        params,
        textures: textures.to_vec(),
        samplers: samplers.to_vec(),
    };
    let file = name.rsplit('/').next().unwrap();
    let stem = file.trim_end_matches(".frag").trim_end_matches(".vert");
    let family = |prefix: &str| stem.starts_with(prefix);
    if name.ends_with(".vert") {
        return e(None, &[], &[]);
    }
    if name.starts_with("surface/") {
        return e(
            Some("SurfaceParams"),
            &[(1, false), (2, false), (3, false)],
            &[5, 6],
        );
    }
    if name.starts_with("border/") {
        return e(Some("BorderParams"), &[], &[]);
    }
    match () {
        _ if family("passthru") => e(None, &[(1, false)], &[5]),
        _ if family("rgbamatte") => e(None, &[(1, false), (2, false)], &[5]),
        _ if family("quad") => e(Some("QuadParams"), &[], &[]),
        _ if family("shadow") => e(Some("ShadowParams"), &[], &[]),
        _ if family("inner_glow") => e(Some("GlowParams"), &[], &[]),
        _ if family("blur1") => e(Some("Blur1Params"), &[(1, false)], &[5]),
        _ if family("blur2") => e(Some("Blur2Params"), &[(1, false)], &[5]),
        _ if family("blurprepare") => e(Some("BlurPrepareParams"), &[(1, false)], &[5]),
        _ if family("blurfinish") => e(Some("BlurFinishParams"), &[(1, false)], &[5]),
        _ if family("frostfinish") || family("heatshimmerfinish") || family("aurorafinish") => {
            e(Some("GlassParams"), &[(1, false)], &[5])
        }
        _ if family("prismfinish") || family("dropsfinish") => {
            e(Some("GlassParams"), &[(1, false), (2, false)], &[5])
        }
        _ if family("hazefinish") => e(Some("HazeParams"), &[(1, false)], &[5]),
        _ if family("acrylicfinish") => e(Some("AcrylicParams"), &[(1, false), (2, false)], &[5]),
        _ if family("ripplefinish") => e(Some("RippleParams"), &[(1, false)], &[5]),
        _ if family("waterstep") => e(Some("WaterStepParams"), &[(1, false)], &[5]),
        _ if family("waterfinish") => e(
            Some("WaterFinishParams"),
            &[(1, false), (3, false)],
            &[5, 6],
        ),
        _ if family("fluidjarfinish") => e(
            Some("FluidFinishParams"),
            &[(1, false), (2, false), (3, false)],
            &[5, 6],
        ),
        _ if family("fluidjarhistoryresample") => {
            e(Some("FluidHistoryParams"), &[(1, false)], &[5])
        }
        _ if family("fluidjartrackingresample") => e(Some("FluidHistoryParams"), &[(1, true)], &[]),
        _ if family("fluidjarinit") => e(Some("FluidSimParams"), &[], &[]),
        _ if family("fluidjarresample") => e(Some("FluidSimParams"), &[(1, false)], &[]),
        _ if family("fluidjarstep") || family("fluidjargraph") => {
            e(Some("FluidSimParams"), &[(1, false), (2, true)], &[])
        }
        _ if family("fluidjartrack") => e(
            Some("FluidSimParams"),
            &[(1, false), (2, true), (3, true)],
            &[],
        ),
        _ if family("fluidjarvisual") => e(
            Some("FluidSimParams"),
            &[(1, false), (2, true), (3, true), (4, false)],
            &[],
        ),
        _ if family("glitch") => e(Some("GlitchParams"), &[(1, false)], &[5]),
        _ => panic!("no expectation for {name}"),
    }
}

/// The colour-management level of a module name: none, a level, or the ICC level.
///
/// The inner glow converts its gradient colour in every variant, so its
/// modules read the colour-management block without a `_cm` level
/// (docs/PICTURE.md, "Decoration colours").
fn cm_level(name: &str) -> (bool, bool) {
    let stem = name
        .rsplit('/')
        .next()
        .unwrap()
        .trim_end_matches(".frag")
        .trim_end_matches("_mirror");
    (
        stem.contains("_cm") || stem == "inner_glow",
        stem.ends_with("_cm_icc"),
    )
}

fn module_reflection(name: &str) -> Reflection {
    let bytes = spirv(name).unwrap_or_else(|| panic!("{name} is not embedded"));
    reflect(&parse_spirv(bytes).unwrap_or_else(|e| panic!("{name}: {e}")))
}

#[test]
fn every_module_is_well_formed_spirv_with_one_main_entry_point() {
    for name in all_modules() {
        let spv = parse_spirv(spirv(&name).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            spv.version, 0x0001_0000,
            "{name}: SPIR-V 1.0, as xtask writes it"
        );
        assert_eq!(spv.entry_points.len(), 1, "{name}");
        assert_eq!(spv.entry_points[0].1, "main", "{name}");
        let model = if name.ends_with(".vert") {
            MODEL_VERTEX
        } else {
            MODEL_FRAGMENT
        };
        assert_eq!(spv.entry_points[0].0, model, "{name}: stage");
        let caps: BTreeSet<u32> = spv.capabilities.iter().copied().collect();
        assert!(
            caps.is_subset(&CAPABILITIES_EVERY_DEVICE_HAS.into_iter().collect()),
            "{name}: capabilities {caps:?} go beyond what every Vulkan device has"
        );
        assert!(caps.contains(&CAPABILITY_SHADER), "{name}");
    }
}

#[test]
fn every_module_fits_the_one_pipeline_layout() {
    let (cm_block, _) = (std140_layout(&glsl_blocks(CM_GLSL)["CmUniforms"]).0, ());
    let cm_offsets: Vec<u32> = cm_block.iter().map(|o| *o as u32).collect();
    let push_offsets = vec![0u32, 48, 64];
    for name in all_modules() {
        let r = module_reflection(&name);
        let expect = expect_of(&name);
        let (is_cm, is_icc) = cm_level(&name);
        let is_vertex = name.ends_with(".vert");
        assert_eq!(
            r.model,
            if is_vertex {
                MODEL_VERTEX
            } else {
                MODEL_FRAGMENT
            },
            "{name}: stage"
        );

        // The push constants: TexPush's three members wherever it is declared (naga keeps declared globals even
        // when a stage does not use them); the vertex shaders use it.
        match &r.push {
            Some(offsets) => assert_eq!(offsets, &push_offsets, "{name}: push constant block"),
            None => assert!(!is_vertex, "{name}: a vertex shader declares TexPush"),
        }

        // Set 0: the colour-management block, and the ICC LUT with its sampler, only at the levels that have them.
        let set0: Vec<(u32, &Descriptor)> = r
            .descriptors
            .iter()
            .filter(|((set, _), _)| *set == layouts::CM_SET)
            .map(|((_, binding), d)| (*binding, d))
            .collect();
        let mut want0: Vec<(u32, Descriptor)> = Vec::new();
        if is_cm {
            want0.push((
                layouts::CM_UNIFORMS_BINDING,
                Descriptor::UniformBuffer(cm_offsets.clone()),
            ));
        }
        if is_icc {
            // texture3D (SPIR-V Dim 3D = 2) and its sampler.
            want0.push((
                layouts::CM_ICC_LUT_BINDING,
                Descriptor::Image {
                    dim: 2,
                    uint: false,
                },
            ));
            want0.push((layouts::CM_ICC_SAMPLER_BINDING, Descriptor::Sampler));
        }
        assert_eq!(
            set0.iter()
                .map(|(b, d)| (*b, (*d).clone()))
                .collect::<Vec<_>>(),
            want0,
            "{name}: set 0"
        );

        // Set 1: the parameter block, the textures (2D images: Dim 2D = 1) and the samplers.
        let mut want1: BTreeMap<u32, Descriptor> = BTreeMap::new();
        if let Some(block) = expect.params {
            let offsets: Vec<u32> = rust_offsets(block).iter().map(|o| *o as u32).collect();
            want1.insert(
                layouts::DRAW_PARAMS_BINDING,
                Descriptor::UniformBuffer(offsets),
            );
        }
        for (binding, uint) in &expect.textures {
            want1.insert(
                *binding,
                Descriptor::Image {
                    dim: 1,
                    uint: *uint,
                },
            );
        }
        for binding in &expect.samplers {
            want1.insert(*binding, Descriptor::Sampler);
        }
        let got1: BTreeMap<u32, Descriptor> = r
            .descriptors
            .iter()
            .filter(|((set, _), _)| *set == layouts::DRAW_SET)
            .map(|((_, binding), d)| (*binding, d.clone()))
            .collect();
        assert_eq!(got1, want1, "{name}: set 1");
        assert!(
            r.descriptors
                .keys()
                .all(|(set, _)| *set <= layouts::DRAW_SET),
            "{name}: sets beyond the layout's two"
        );
    }
}

#[test]
fn stage_interfaces_follow_the_vertex_shaders() {
    let tex = module_reflection(TEX_VERTEX_MODULE);
    let mesh = module_reflection(TEX_MESH_VERTEX_MODULE);
    // v_texcoord (vec2) at 0 and v_color (vec4) at 1, from both vertex shaders.
    assert_eq!(tex.outputs, BTreeMap::from([(0, 2), (1, 4)]));
    assert_eq!(mesh.outputs, tex.outputs);
    assert!(tex.inputs.is_empty(), "tex.vert has no vertex buffer");
    assert_eq!(
        mesh.inputs,
        BTreeMap::from([(0, 2), (1, 2)]),
        "pos and texcoord"
    );
    for name in all_modules().into_iter().filter(|n| n.ends_with(".frag")) {
        let r = module_reflection(&name);
        for (location, count) in &r.inputs {
            assert_eq!(
                tex.outputs.get(location),
                Some(count),
                "{name}: input {location}"
            );
        }
        // The colour attachment, and the mirror's second one.
        let want: BTreeMap<u32, u32> = if name.ends_with("_mirror.frag") {
            BTreeMap::from([(0, 4), (1, 4)])
        } else {
            BTreeMap::from([(0, 4)])
        };
        assert_eq!(r.outputs, want, "{name}: colour outputs");
    }
    // v_color (location 1) is read only by the programs whose colour comes from the push constants.
    for name in all_modules().into_iter().filter(|n| n.ends_with(".frag")) {
        let r = module_reflection(&name);
        let reads_color = name.starts_with("quad")
            || name.starts_with("shadow")
            || name.starts_with("inner_glow");
        assert_eq!(r.inputs.contains_key(&1), reads_color, "{name}: v_color");
    }
}

#[test]
fn the_integer_fluid_passes_write_unsigned_integers() {
    // fluidjargraph, fluidjartrack and fluidjartrackingresample have `uvec4` colour outputs: R16G16B16A16_UINT
    // targets. The structural parse above checks the component count only, so look at the component type here.
    for name in [
        "blur/fluidjargraph.frag",
        "blur/fluidjartrack.frag",
        "blur/fluidjartrackingresample.frag",
    ] {
        let spv = parse_spirv(spirv(name).unwrap()).unwrap();
        let outputs: Vec<u32> = spv
            .variables
            .iter()
            .filter(|(_, _, class)| *class == CLASS_OUTPUT)
            .map(|(_, ty, _)| spv.pointee(*ty).1)
            .collect();
        assert_eq!(outputs.len(), 1, "{name}");
        let Some(Ty::Vector {
            component,
            count: 4,
        }) = spv.types.get(&outputs[0])
        else {
            panic!("{name}: the output is no 4-vector");
        };
        assert!(
            matches!(spv.types.get(component), Some(Ty::Int { signed: false })),
            "{name}: the output is a uvec4"
        );
    }
    // The other fluid passes write floats (RGBA16F targets).
    for name in [
        "blur/fluidjarinit.frag",
        "blur/fluidjarstep.frag",
        "blur/fluidjarvisual.frag",
    ] {
        let spv = parse_spirv(spirv(name).unwrap()).unwrap();
        let (_, ty, _) = *spv
            .variables
            .iter()
            .find(|(_, _, class)| *class == CLASS_OUTPUT)
            .unwrap();
        let Some(Ty::Vector { component, .. }) = spv.types.get(&spv.pointee(ty).1) else {
            panic!("{name}: no vector output");
        };
        assert!(
            matches!(spv.types.get(component), Some(Ty::Float)),
            "{name}"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------
// The sources.

#[test]
fn sources_name_their_licence_and_carry_no_trace_of_a_machine() {
    let glsl = shaders_dir().join("glsl");
    let mut files = Vec::new();
    sources_below(&glsl, &glsl, &mut files);
    assert!(files.len() > 100, "{} source files", files.len());
    for file in files {
        let path = glsl.join(&file);
        let text = std::fs::read_to_string(&path).unwrap();
        let name = file.display();
        let first = text.lines().next().unwrap();
        if file.extension().is_some_and(|e| e == "frag" || e == "vert") {
            assert_eq!(
                first, "#version 450",
                "{name}: stage files are Vulkan GLSL 450"
            );
        }
        // Every file names its licence in the header.
        let header: String = text.lines().take(8).collect::<Vec<_>>().join("\n");
        assert!(
            header.contains("SPDX-License-Identifier: "),
            "{name}: no licence in the header"
        );
        for needle in ["/home/", "/Users/", "/tmp/", "/.git/", "hypertk-", "TODO"] {
            assert!(!text.contains(needle), "{name} contains {needle:?}");
        }
        assert!(text.is_ascii(), "{name}: non-ASCII text");
    }
}
