// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-core; docs/PICTURE.md section
// "User screen shaders". render-vulkan's `VulkanImpl::apply_screen_shader`
// and the final pass use it.
//
// The user's `decoration:screen_shader` is a GLSL ES 3.00 (or 3.20) fragment shader written against the GLES interface (`uniform sampler2D tex`, loose uniforms such as `time`, `wl_output`, `fullSize`, `pointer_*`, `in vec2 v_texcoord`). HyperWM compiles it at run time in-process with naga 30.0.1 (the version xtask uses; no external compiler) after `adapt` rewrites that interface onto Vulkan: the loose uniforms become one std140 block at set 1 binding 0 (`SCREEN_SHADER_PARAMS_BINDING`) in declaration order, `tex` becomes a texture at set 1 binding 1 and a sampler at set 1 binding 5 (the binding numbers of render::vk::shader_layouts), `#version 300/320 es` becomes `#version 450` with the precision statements kept as no-ops, and the vertex shader is `tex.vert` for both versions. `const in` parameter qualifiers lose the `const` (naga does not take them). A shader the adapter or naga rejects is reported on the error overlay as a failed compile, and the screen is drawn without it.

use std::path::Path;

/// The descriptor set of the adapted shader (render::vk::shader_layouts'
/// draw set).
pub const SCREEN_SHADER_SET: u32 = 1;
/// The binding of the block holding the loose uniforms.
pub const SCREEN_SHADER_PARAMS_BINDING: u32 = 0;
/// The binding of `tex`'s texture.
pub const SCREEN_SHADER_TEXTURE_BINDING: u32 = 1;
/// The binding of `tex`'s sampler.
pub const SCREEN_SHADER_SAMPLER_BINDING: u32 = 5;

/// The uniforms of the screen-shader interface that a screen shader can use,
/// with their GLSL names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenShaderUniform {
    /// `proj`.
    Proj,
    /// `tex` (the texture, not part of the block).
    Tex,
    /// The full size.
    FullSize,
    /// The full size untransformed.
    FullSizeUntransformed,
    /// `time`.
    Time,
    /// `wl_output`.
    WlOutput,
    /// `pointer_position`.
    PointerPosition,
    /// `pointer_shape`.
    PointerShape,
    /// `pointer_switch_time`.
    PointerSwitchTime,
    /// `pointer_shape_previous`.
    PointerShapePrevious,
    /// `pointer_pressed_positions`.
    PointerPressedPositions,
    /// `pointer_hidden`.
    PointerHidden,
    /// `pointer_killing`.
    PointerKilling,
    /// `pointer_pressed_times`.
    PointerPressedTimes,
    /// `pointer_pressed_killed`.
    PointerPressedKilled,
    /// `pointer_pressed_touched`.
    PointerPressedTouched,
    /// `pointer_inactive_timeout`.
    PointerInactiveTimeout,
    /// `pointer_last_active`.
    PointerLastActive,
    /// `pointer_size`.
    PointerSize,
}

impl ScreenShaderUniform {
    /// The uniforms `apply_screen_shader` warns about while
    /// `debug:damage_tracking` is on (`time` only outside the crash glitch).
    pub const REQUIRE_NO_DAMAGE: [ScreenShaderUniform; 11] = [
        ScreenShaderUniform::Time,
        ScreenShaderUniform::PointerPosition,
        ScreenShaderUniform::PointerPressedPositions,
        ScreenShaderUniform::PointerPressedTimes,
        ScreenShaderUniform::PointerPressedKilled,
        ScreenShaderUniform::PointerPressedTouched,
        ScreenShaderUniform::PointerLastActive,
        ScreenShaderUniform::PointerHidden,
        ScreenShaderUniform::PointerKilling,
        ScreenShaderUniform::PointerShape,
        ScreenShaderUniform::PointerShapePrevious,
    ];

    /// The name `apply_screen_shader`'s warning prints.
    pub fn name(self) -> &'static str {
        match self {
            ScreenShaderUniform::Proj => "proj",
            ScreenShaderUniform::Tex => "tex",
            ScreenShaderUniform::FullSize => "fullSize",
            ScreenShaderUniform::FullSizeUntransformed => "fullSizeUntransformed",
            ScreenShaderUniform::Time => "time",
            ScreenShaderUniform::WlOutput => "wl_output",
            ScreenShaderUniform::PointerPosition => "pointer_position",
            ScreenShaderUniform::PointerShape => "pointer_shape",
            ScreenShaderUniform::PointerSwitchTime => "pointer_switch_time",
            ScreenShaderUniform::PointerShapePrevious => "pointer_shape_previous",
            ScreenShaderUniform::PointerPressedPositions => "pointer_pressed_positions",
            ScreenShaderUniform::PointerHidden => "pointer_hidden",
            ScreenShaderUniform::PointerKilling => "pointer_killing",
            ScreenShaderUniform::PointerPressedTimes => "pointer_pressed_times",
            ScreenShaderUniform::PointerPressedKilled => "pointer_pressed_killed",
            ScreenShaderUniform::PointerPressedTouched => "pointer_pressed_touched",
            ScreenShaderUniform::PointerInactiveTimeout => "pointer_inactive_timeout",
            ScreenShaderUniform::PointerLastActive => "pointer_last_active",
            ScreenShaderUniform::PointerSize => "pointer_size",
        }
    }
}

/// A uniform of the adapted block: where the final pass writes its value.
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenShaderField {
    /// Which uniform.
    pub uniform: ScreenShaderUniform,
    /// Byte offset in the block (std140).
    pub offset: u32,
    /// Byte size (arrays included).
    pub size: u32,
}

/// The result of `adapt`.
#[derive(Clone, Debug, PartialEq)]
pub struct AdaptedScreenShader {
    /// GLSL 450 with Vulkan bindings, for naga's GLSL frontend.
    pub source: String,
    /// The block's fields, in declaration order; unknown loose uniforms are
    /// kept in the block and stay zero, as unset GLES uniforms do.
    pub fields: Vec<ScreenShaderField>,
    /// The block's size in bytes.
    pub block_size: u32,
}

/// A compiled screen shader.
#[derive(Clone, Debug, PartialEq)]
pub struct CompiledScreenShader {
    /// The fragment module (SPIR-V words).
    pub spirv: Vec<u32>,
    /// The block layout (`AdaptedScreenShader::fields`).
    pub fields: Vec<ScreenShaderField>,
    /// The block's size in bytes.
    pub block_size: u32,
}

impl CompiledScreenShader {
    /// Whether the shader uses `uniform` (it declares a field for it; `Tex` always counts).
    pub fn uses(&self, uniform: ScreenShaderUniform) -> bool {
        uniform == ScreenShaderUniform::Tex || self.fields.iter().any(|f| f.uniform == uniform)
    }
}

/// Why a screen shader was not applied; the messages are the error
/// overlay's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScreenShaderError {
    /// "Screen shader parser: Failed to check screen shader path: {}".
    CheckPath(String),
    /// "Screen shader parser: Screen shader path is not a regular file".
    NotRegularFile,
    /// "Screen shader parser: Failed to open screen shader".
    Open,
    /// The interface could not be mapped (unsupported declaration).
    Adapt(String),
    /// naga rejected the adapted source (parse, validation or SPIR-V
    /// output), with its message.
    Compile(String),
}

impl std::fmt::Display for ScreenShaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScreenShaderError::CheckPath(e) => {
                write!(
                    f,
                    "Screen shader parser: Failed to check screen shader path: {e}"
                )
            }
            ScreenShaderError::NotRegularFile => {
                f.write_str("Screen shader parser: Screen shader path is not a regular file")
            }
            ScreenShaderError::Open => {
                f.write_str("Screen shader parser: Failed to open screen shader")
            }
            ScreenShaderError::Adapt(e) => write!(f, "Screen shader: {e}"),
            ScreenShaderError::Compile(e) => write!(f, "Screen shader: {e}"),
        }
    }
}

impl std::error::Error for ScreenShaderError {}

/// The options of naga's GLSL frontend for the adapted source (a fragment
/// shader, no extra defines).
pub fn frontend_options() -> naga::front::glsl::Options {
    naga::front::glsl::Options::from(naga::ShaderStage::Fragment)
}

/// Reads the shader file (`apply_screen_shader`'s checks): `path` is already
/// absolute (resolved against the configuration's path by the caller).
pub fn read(path: &Path) -> Result<String, ScreenShaderError> {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => {}
        Ok(_) => return Err(ScreenShaderError::NotRegularFile),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // a missing file is not an error here
            return Err(ScreenShaderError::NotRegularFile);
        }
        Err(e) => return Err(ScreenShaderError::CheckPath(e.to_string())),
    }

    let bytes = std::fs::read(path).map_err(|_| ScreenShaderError::Open)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The prefix of the names the adapter declares (never a user name).
const PREFIX: &str = "hyperwm_ss_";

/// The std140 size and alignment of a GLSL type (scalars, vectors and
/// matrices of float, int and uint; `bool` is stored as `int`).
fn std140_type(ty: &str) -> Option<(u32, u32)> {
    Some(match ty {
        "float" | "int" | "uint" | "bool" => (4, 4),
        "vec2" | "ivec2" | "uvec2" => (8, 8),
        "vec3" | "ivec3" | "uvec3" => (12, 16),
        "vec4" | "ivec4" | "uvec4" => (16, 16),
        "mat2" | "mat2x2" => (32, 16),
        "mat3" | "mat3x3" => (48, 16),
        "mat4" | "mat4x4" => (64, 16),
        "mat2x3" => (32, 16),
        "mat2x4" => (32, 16),
        "mat3x2" => (48, 16),
        "mat3x4" => (48, 16),
        "mat4x2" => (64, 16),
        "mat4x3" => (64, 16),
        _ => return None,
    })
}

/// The interface uniform a loose uniform's name stands for.
fn known_uniform(name: &str) -> Option<ScreenShaderUniform> {
    Some(match name {
        "proj" => ScreenShaderUniform::Proj,
        "fullSize" | "screen_size" | "screenSize" => ScreenShaderUniform::FullSize,
        "fullSizeUntransformed" => ScreenShaderUniform::FullSizeUntransformed,
        "time" => ScreenShaderUniform::Time,
        "wl_output" => ScreenShaderUniform::WlOutput,
        "pointer_position" => ScreenShaderUniform::PointerPosition,
        "pointer_shape" => ScreenShaderUniform::PointerShape,
        "pointer_switch_time" => ScreenShaderUniform::PointerSwitchTime,
        "pointer_shape_previous" => ScreenShaderUniform::PointerShapePrevious,
        "pointer_pressed_positions" => ScreenShaderUniform::PointerPressedPositions,
        "pointer_hidden" => ScreenShaderUniform::PointerHidden,
        "pointer_killing" => ScreenShaderUniform::PointerKilling,
        "pointer_pressed_times" => ScreenShaderUniform::PointerPressedTimes,
        "pointer_pressed_killed" => ScreenShaderUniform::PointerPressedKilled,
        "pointer_pressed_touched" => ScreenShaderUniform::PointerPressedTouched,
        "pointer_inactive_timeout" => ScreenShaderUniform::PointerInactiveTimeout,
        "pointer_last_active" => ScreenShaderUniform::PointerLastActive,
        "pointer_size" => ScreenShaderUniform::PointerSize,
        _ => return None,
    })
}

/// Replaces comments by spaces (newlines are kept, so line numbers stay).
fn strip_comments(source: &str) -> String {
    let bytes = source.as_bytes();
    let mut out = String::with_capacity(source.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i < bytes.len()
                && !(bytes[i] == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/')
            {
                if bytes[i] == b'\n' {
                    out.push('\n');
                }
                i += 1;
            }
            i += 2;
            out.push(' ');
        } else {
            let ch = source[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

/// One top-level piece of the source.
enum Piece {
    /// A preprocessor line (with its continuation lines).
    Directive(String),
    /// A declaration ending with `;` (without it).
    Declaration(String),
    /// Anything else (function definitions, whitespace), kept verbatim.
    Verbatim(String),
}

/// Splits comment-free source into top-level pieces.
fn split_top_level(source: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    let mut depth = 0i32;
    let mut at_line_start = true;
    let mut chars = source.chars().peekable();
    while let Some(c) = chars.next() {
        if at_line_start && c == '#' && depth == 0 {
            let mut line = String::from("#");
            while let Some(&n) = chars.peek() {
                if n == '\n' {
                    if line.ends_with('\\') {
                        line.push(n);
                        chars.next();
                        continue;
                    }
                    break;
                }
                line.push(n);
                chars.next();
            }
            if !current.trim().is_empty() {
                // a directive inside a declaration: keep the order
                pieces.push(Piece::Verbatim(std::mem::take(&mut current)));
            } else if !current.is_empty() {
                pieces.push(Piece::Verbatim(std::mem::take(&mut current)));
            }
            pieces.push(Piece::Directive(line));
            continue;
        }
        if c == '\n' {
            at_line_start = true;
            current.push(c);
            continue;
        }
        if !c.is_whitespace() {
            at_line_start = false;
        }
        match c {
            '{' => {
                depth += 1;
                current.push(c);
            }
            '}' => {
                depth -= 1;
                current.push(c);
                if depth == 0 {
                    let head = current.split('{').next().unwrap_or("");
                    if head.contains('(') {
                        // a function definition ends at its closing brace
                        pieces.push(Piece::Verbatim(std::mem::take(&mut current)));
                    }
                }
            }
            ';' if depth == 0 => {
                let leading_len = current.len() - current.trim_start().len();
                let (ws, decl) = current.split_at(leading_len);
                if !ws.is_empty() {
                    pieces.push(Piece::Verbatim(ws.to_string()));
                }
                pieces.push(Piece::Declaration(decl.to_string()));
                current.clear();
            }
            _ => current.push(c),
        }
    }
    if !current.is_empty() {
        pieces.push(Piece::Verbatim(current));
    }
    pieces
}

/// Splits a declaration into tokens (identifiers, numbers and punctuation).
fn tokens(decl: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    for c in decl.chars() {
        if c.is_alphanumeric() || c == '_' || c == '.' {
            word.push(c);
        } else {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            if !c.is_whitespace() {
                out.push(c.to_string());
            }
        }
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// Whether a token is a precision, interpolation or storage qualifier the
/// adapter drops from a declaration.
fn is_dropped_qualifier(t: &str) -> bool {
    matches!(
        t,
        "lowp"
            | "mediump"
            | "highp"
            | "flat"
            | "smooth"
            | "noperspective"
            | "centroid"
            | "invariant"
    )
}

/// Drops `const` from `const in` parameter qualifiers: GLSL ES allows them,
/// naga's GLSL frontend does not take them, and on a parameter `const` only
/// forbids writes to it.
fn drop_const_in(text: &str) -> String {
    let bytes = text.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        if text[i..].starts_with("const") && (i == 0 || !is_word(bytes[i - 1])) {
            let mut j = i + "const".len();
            if j < bytes.len() && bytes[j].is_ascii_whitespace() {
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if text[j..].starts_with("in") && (j + 2 >= bytes.len() || !is_word(bytes[j + 2])) {
                    i = j;
                    continue;
                }
            }
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// A loose uniform of the user's shader.
struct LooseUniform {
    ty: String,
    name: String,
    count: Option<u32>,
}

/// Maps the GLES screen-shader interface onto Vulkan bindings (see the
/// note at the top of the file).
pub fn adapt(source: &str) -> Result<AdaptedScreenShader, ScreenShaderError> {
    let clean = strip_comments(source);
    let pieces = split_top_level(&clean);

    let mut body = String::new();
    let mut uniforms: Vec<LooseUniform> = Vec::new();
    let mut samplers: Vec<String> = Vec::new();
    let mut next_input_location = 2u32;
    let mut has_version = false;

    for piece in pieces {
        match piece {
            Piece::Directive(line) => {
                let directive = line.trim_start_matches('#').trim_start();
                if directive.starts_with("version") {
                    has_version = true;
                    // `#version 300 es` / `#version 320 es` become `#version 450` (written first)
                    body.push('\n');
                } else if directive.starts_with("extension") {
                    // GLES extensions (external images and the like) have no Vulkan counterpart here
                    body.push('\n');
                } else {
                    body.push_str(&line);
                }
            }
            Piece::Verbatim(text) => body.push_str(&drop_const_in(&text)),
            Piece::Declaration(decl) => {
                let toks = tokens(&decl);
                let mut i = 0;
                // a layout qualifier of the user's own is dropped (the adapter assigns locations)
                if toks.first().map(String::as_str) == Some("layout") {
                    let mut depth = 0;
                    while i < toks.len() {
                        match toks[i].as_str() {
                            "(" => depth += 1,
                            ")" => {
                                depth -= 1;
                                if depth == 0 {
                                    i += 1;
                                    break;
                                }
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                }
                let rest: Vec<&str> = toks[i..]
                    .iter()
                    .map(String::as_str)
                    .filter(|t| !is_dropped_qualifier(t))
                    .collect();
                match rest.first().copied() {
                    Some("uniform") => {
                        if rest.contains(&"{") {
                            return Err(ScreenShaderError::Adapt(
                                "uniform blocks are not supported in screen shaders".to_string(),
                            ));
                        }
                        if rest.contains(&"=") {
                            return Err(ScreenShaderError::Adapt(
                                "uniform initializers are not supported in screen shaders"
                                    .to_string(),
                            ));
                        }
                        let Some(ty) = rest.get(1) else {
                            return Err(ScreenShaderError::Adapt(format!(
                                "malformed declaration: {}",
                                decl.trim()
                            )));
                        };
                        let mut j = 2;
                        while j < rest.len() {
                            let name = rest[j];
                            j += 1;
                            let mut count = None;
                            if rest.get(j) == Some(&"[") {
                                let n = rest.get(j + 1).and_then(|n| n.parse::<u32>().ok());
                                if n.is_none() || rest.get(j + 2) != Some(&"]") {
                                    return Err(ScreenShaderError::Adapt(format!(
                                        "the size of the uniform array '{name}' must be an integer literal"
                                    )));
                                }
                                count = n;
                                j += 3;
                            }
                            if *ty == "sampler2D" || *ty == "samplerExternalOES" {
                                samplers.push(name.to_string());
                            } else if std140_type(ty).is_some() {
                                uniforms.push(LooseUniform {
                                    ty: ty.to_string(),
                                    name: name.to_string(),
                                    count,
                                });
                            } else {
                                return Err(ScreenShaderError::Adapt(format!(
                                    "the uniform '{name}' has the unsupported type '{ty}'"
                                )));
                            }
                            if rest.get(j) == Some(&",") {
                                j += 1;
                            }
                        }
                    }
                    Some(q @ ("in" | "out")) if !rest.contains(&"(") => {
                        let ty = rest.get(1).copied().unwrap_or("");
                        let names: Vec<&str> = rest[2.min(rest.len())..]
                            .iter()
                            .copied()
                            .filter(|t| *t != ",")
                            .collect();
                        for name in names {
                            let location = if q == "out" || name == "v_texcoord" {
                                0
                            } else if name == "v_color" {
                                1
                            } else {
                                let l = next_input_location;
                                next_input_location += 1;
                                l
                            };
                            body.push_str(&format!(
                                "layout(location = {location}) {q} {ty} {name};"
                            ));
                        }
                    }
                    _ => {
                        body.push_str(&decl);
                        body.push(';');
                    }
                }
            }
        }
    }

    let _ = has_version;

    // the block, in declaration order, with std140 offsets
    let mut fields = Vec::new();
    let mut block_decls = String::new();
    let mut defines = String::new();
    let mut offset = 0u32;
    for u in &uniforms {
        let (size, align) = std140_type(&u.ty).expect("checked above");
        let (size, align) = match u.count {
            // arrays: every element is aligned to 16 bytes
            Some(n) => (size.div_ceil(16) * 16 * n, 16),
            None => (size, align),
        };
        offset = offset.div_ceil(align) * align;
        if let Some(uniform) = known_uniform(&u.name) {
            fields.push(ScreenShaderField {
                uniform,
                offset,
                size,
            });
        }
        let array = u.count.map(|n| format!("[{n}]")).unwrap_or_default();
        if u.ty == "bool" {
            // bool is not host-shareable: stored as int, read through a macro
            block_decls.push_str(&format!("    int {PREFIX}bool_{}{array};\n", u.name));
            if u.count.is_some() {
                defines.push_str(&format!("#define {} {PREFIX}bool_{}\n", u.name, u.name));
            } else {
                defines.push_str(&format!(
                    "#define {} ({PREFIX}bool_{} != 0)\n",
                    u.name, u.name
                ));
            }
        } else {
            block_decls.push_str(&format!("    {} {}{array};\n", u.ty, u.name));
        }
        offset += size;
    }
    let block_size = offset.div_ceil(16) * 16;

    let mut out = String::from("#version 450\n");
    if !uniforms.is_empty() {
        out.push_str(&format!(
            "layout(set = {SCREEN_SHADER_SET}, binding = {SCREEN_SHADER_PARAMS_BINDING}, std140) uniform {PREFIX}params {{\n{block_decls}}};\n"
        ));
    }
    out.push_str(&format!(
        "layout(set = {SCREEN_SHADER_SET}, binding = {SCREEN_SHADER_TEXTURE_BINDING}) uniform texture2D {PREFIX}texture;\n"
    ));
    out.push_str(&format!(
        "layout(set = {SCREEN_SHADER_SET}, binding = {SCREEN_SHADER_SAMPLER_BINDING}) uniform sampler {PREFIX}sampler;\n"
    ));
    for name in &samplers {
        // every sampler uniform reads texture unit 0, where GLES binds `tex`
        out.push_str(&format!(
            "#define {name} sampler2D({PREFIX}texture, {PREFIX}sampler)\n"
        ));
    }
    out.push_str(&defines);
    out.push_str(&body);

    Ok(AdaptedScreenShader {
        source: out,
        fields,
        block_size,
    })
}

/// `adapt`, then naga's GLSL frontend, validation and SPIR-V output (the
/// options xtask builds the committed shaders with).
pub fn compile(source: &str) -> Result<CompiledScreenShader, ScreenShaderError> {
    let adapted = adapt(source)?;

    let mut frontend = naga::front::glsl::Frontend::default();
    let module = frontend
        .parse(&frontend_options(), &adapted.source)
        .map_err(|errors| ScreenShaderError::Compile(errors.emit_to_string(&adapted.source)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| ScreenShaderError::Compile(e.emit_to_string(&adapted.source)))?;
    let options = naga::back::spv::Options {
        lang_version: (1, 0),
        flags: naga::back::spv::WriterFlags::empty(),
        force_loop_bounding: false,
        zero_initialize_workgroup_memory: naga::back::spv::ZeroInitializeWorkgroupMemoryMode::None,
        ray_query_initialization_tracking: false,
        trace_ray_argument_validation: false,
        emit_int_div_checks: false,
        ..naga::back::spv::Options::default()
    };
    let spirv = naga::back::spv::write_vec(&module, &info, &options, None)
        .map_err(|e| ScreenShaderError::Compile(format!("SPIR-V output failed: {e}")))?;

    Ok(CompiledScreenShader {
        spirv,
        fields: adapted.fields,
        block_size: adapted.block_size,
    })
}
