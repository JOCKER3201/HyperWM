//! `cargo xtask shaders [--check]` (vulkan-core): compiles every GLSL shader
//! (`*.vert`, `*.frag`, `*.comp`) under `crates/*/shaders/glsl/` to
//! `crates/*/shaders/spv/<path>.spv` with naga (GLSL frontend, SPIR-V
//! backend), resolving the `#include`s of the colour-management helpers;
//! `--check` compiles in memory and fails when a committed `.spv` differs or
//! is missing, or when a `.spv` has no source any more.
//!
//! Paths given after the options (`cargo xtask shaders crates/vulkan/shaders/glsl/solid.frag`,
//! or a directory) restrict the task to the shaders below them; without
//! paths it covers the whole workspace.
//!
//! `<path>` is the shader's path below `shaders/glsl` with its extension
//! (`glsl/cm/cm_example.frag` becomes `spv/cm/cm_example.frag.spv`). Files
//! with other extensions (`.glsl`, `.h`) are only included.
//!
//! `#include "file"` is resolved before naga sees the source (naga's GLSL
//! preprocessor has no include support): relative to the including file,
//! then to the `shaders/glsl` root, then to the shared helper root
//! `crates/vulkan/shaders/glsl` (so the renderer's shaders in
//! `crates/compositor/shaders/glsl` include `cm/CM.glsl` from
//! hyperwm-vulkan; docs/PICTURE.md). Each file is included once per shader
//! (as with `#pragma once`), so diamond includes of helper headers work;
//! include cycles are errors. `#extension GL_GOOGLE_include_directive` and
//! `#extension GL_ARB_shading_language_include` lines are dropped.
//!
//! The SPIR-V options are fixed (SPIR-V 1.0, no debug information, no
//! coordinate-space adjustment, none of naga's WGSL safety rewrites), so the
//! output depends only on the sources and on the naga version.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

/// The extensions of shader stages, and their stage.
const STAGES: [(&str, naga::ShaderStage); 3] = [
    ("vert", naga::ShaderStage::Vertex),
    ("frag", naga::ShaderStage::Fragment),
    ("comp", naga::ShaderStage::Compute),
];

/// How deep includes may nest before the include is treated as a cycle.
const MAX_INCLUDE_DEPTH: usize = 32;

/// The GLSL root every crate's shaders may include from after their own
/// (the colour-management helpers of hyperwm-vulkan), relative to the
/// workspace root.
pub const SHARED_INCLUDE_ROOT: &str = "crates/vulkan/shaders/glsl";

pub fn run(args: Vec<String>) -> ExitCode {
    let mut check = false;
    let root = workspace_root();
    let mut filters = Vec::new();
    for arg in &args {
        match arg.as_str() {
            "--check" => check = true,
            other if other.starts_with('-') => {
                eprintln!(
                    "xtask shaders: unknown option `{other}` (usage: cargo xtask shaders [--check] [PATH...])"
                );
                return ExitCode::from(2);
            }
            path => {
                let path = Path::new(path);
                let absolute = if path.is_absolute() {
                    path.to_path_buf()
                } else {
                    std::env::current_dir()
                        .map(|dir| dir.join(path))
                        .unwrap_or_else(|_| root.join(path))
                };
                filters.push(absolute.canonicalize().unwrap_or(absolute));
            }
        }
    }
    let mode = if check { Mode::Check } else { Mode::Write };
    match process_workspace_filtered(&root, mode, &filters) {
        Ok(report) => {
            for line in &report.lines {
                println!("{line}");
            }
            if report.problems.is_empty() {
                if check {
                    println!("xtask shaders: {} shader(s) up to date", report.compiled);
                } else {
                    println!("xtask shaders: {} shader(s) compiled", report.compiled);
                }
                ExitCode::SUCCESS
            } else {
                for problem in &report.problems {
                    eprintln!("xtask shaders: {problem}");
                }
                if check {
                    eprintln!("xtask shaders: run `cargo xtask shaders` to update the SPIR-V");
                }
                ExitCode::FAILURE
            }
        }
        Err(e) => {
            eprintln!("xtask shaders: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The workspace root (the parent of the xtask crate).
pub fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
        .to_path_buf()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Write changed `.spv` files and remove the ones without source.
    Write,
    /// Change nothing; report differences as problems.
    Check,
}

#[derive(Debug, Default)]
pub struct Report {
    /// Shaders compiled.
    pub compiled: usize,
    /// What was written or removed.
    pub lines: Vec<String>,
    /// Compile errors, and in check mode stale, missing or orphaned files.
    pub problems: Vec<String>,
}

/// Every `crates/<crate>/shaders` directory that has a `glsl` subdirectory.
pub fn shader_roots(workspace: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    for entry in std::fs::read_dir(workspace.join("crates"))? {
        let shaders = entry?.path().join("shaders");
        if shaders.join("glsl").is_dir() {
            roots.push(shaders);
        }
    }
    roots.sort();
    Ok(roots)
}

/// Every file below `dir`, sorted, as paths relative to `base`.
fn files_below(dir: &Path, base: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if !dir.is_dir() {
        return Ok(());
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)?
        .map(|e| e.map(|e| e.path()))
        .collect::<Result<_, _>>()?;
    entries.sort();
    for path in entries {
        if path.is_dir() {
            files_below(&path, base, out)?;
        } else {
            out.push(
                path.strip_prefix(base)
                    .expect("below the base")
                    .to_path_buf(),
            );
        }
    }
    Ok(())
}

/// The stage of a shader source file, by extension.
pub fn stage_of(path: &Path) -> Option<naga::ShaderStage> {
    let ext = path.extension()?.to_str()?;
    STAGES
        .iter()
        .find(|(e, _)| *e == ext)
        .map(|(_, stage)| *stage)
}

/// The `.spv` path of a shader below `spv/`.
fn spv_name(relative: &Path) -> PathBuf {
    let mut name = relative.as_os_str().to_owned();
    name.push(".spv");
    PathBuf::from(name)
}

#[cfg(test)]
pub fn process_workspace(workspace: &Path, mode: Mode) -> Result<Report, String> {
    process_workspace_filtered(workspace, mode, &[])
}

/// [`process_workspace`] restricted to the shaders below one of `filters`
/// (absolute paths; empty: everything).
pub fn process_workspace_filtered(
    workspace: &Path,
    mode: Mode,
    filters: &[PathBuf],
) -> Result<Report, String> {
    let mut report = Report::default();
    let roots = shader_roots(workspace).map_err(|e| format!("cannot list crates: {e}"))?;
    let workspace = workspace
        .canonicalize()
        .unwrap_or_else(|_| workspace.to_path_buf());
    for shaders in roots {
        let shaders = shaders.canonicalize().unwrap_or(shaders);
        process_root(&workspace, &shaders, mode, filters, &mut report)?;
    }
    Ok(report)
}

/// Whether a source (absolute path) is selected by the filters.
fn selected(path: &Path, filters: &[PathBuf]) -> bool {
    filters.is_empty() || filters.iter().any(|filter| path.starts_with(filter))
}

fn display(workspace: &Path, path: &Path) -> String {
    path.strip_prefix(workspace)
        .unwrap_or(path)
        .display()
        .to_string()
}

fn process_root(
    workspace: &Path,
    shaders: &Path,
    mode: Mode,
    filters: &[PathBuf],
    report: &mut Report,
) -> Result<(), String> {
    let glsl = shaders.join("glsl");
    let spv = shaders.join("spv");
    let shared = [workspace.join(SHARED_INCLUDE_ROOT)];
    let mut sources = Vec::new();
    files_below(&glsl, &glsl, &mut sources)
        .map_err(|e| format!("cannot list {}: {e}", glsl.display()))?;
    let mut expected: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    for relative in sources
        .iter()
        .filter(|p| stage_of(p).is_some() && selected(&glsl.join(p), filters))
    {
        let path = glsl.join(relative);
        report.compiled += 1;
        match compile_file(&path, &glsl, &shared) {
            Ok(words) => {
                let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
                expected.insert(spv_name(relative), bytes);
            }
            Err(e) => report
                .problems
                .push(format!("{}: {e}", display(workspace, &path))),
        }
    }

    for (name, bytes) in &expected {
        let path = spv.join(name);
        let current = std::fs::read(&path).ok();
        if current.as_deref() == Some(bytes.as_slice()) {
            continue;
        }
        match mode {
            Mode::Check => {
                let what = if current.is_some() {
                    "is stale"
                } else {
                    "is missing"
                };
                report
                    .problems
                    .push(format!("{} {what}", display(workspace, &path)));
            }
            Mode::Write => {
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)
                        .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
                }
                std::fs::write(&path, bytes)
                    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
                report
                    .lines
                    .push(format!("wrote {}", display(workspace, &path)));
            }
        }
    }

    let mut existing = Vec::new();
    files_below(&spv, &spv, &mut existing)
        .map_err(|e| format!("cannot list {}: {e}", spv.display()))?;
    for name in existing
        .iter()
        .filter(|p| p.extension().is_some_and(|e| e == "spv"))
    {
        if expected.contains_key(name) {
            continue;
        }
        // A shader that failed to compile keeps its old output; filtered
        // runs leave everything outside the filters alone.
        let source = glsl.join(name.with_extension(""));
        if source.is_file() || !selected(&source, filters) {
            continue;
        }
        let path = spv.join(name);
        match mode {
            Mode::Check => report
                .problems
                .push(format!("{} has no GLSL source", display(workspace, &path))),
            Mode::Write => {
                std::fs::remove_file(&path)
                    .map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
                report
                    .lines
                    .push(format!("removed {}", display(workspace, &path)));
            }
        }
    }
    Ok(())
}

/// Compiles one shader file (stage by extension) to SPIR-V words; includes
/// are looked up beside the file, in `glsl_root`, then in `shared_roots`
/// ([`SHARED_INCLUDE_ROOT`] for the workspace's shaders).
pub fn compile_file(
    path: &Path,
    glsl_root: &Path,
    shared_roots: &[PathBuf],
) -> Result<Vec<u32>, String> {
    let stage = stage_of(path).ok_or_else(|| "not a shader stage file".to_owned())?;
    let source = preprocess(path, glsl_root, shared_roots, &|p| {
        std::fs::read_to_string(p).map_err(|e| e.to_string())
    })?;
    compile_source(&source, stage)
}

/// Compiles GLSL source (includes already resolved) to SPIR-V words.
pub fn compile_source(source: &str, stage: naga::ShaderStage) -> Result<Vec<u32>, String> {
    let mut frontend = naga::front::glsl::Frontend::default();
    let module = frontend
        .parse(&naga::front::glsl::Options::from(stage), source)
        .map_err(|errors| format!("GLSL errors:\n{}", errors.emit_to_string(source)))?;
    let info = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::all(),
    )
    .validate(&module)
    .map_err(|e| format!("validation failed: {}", e.emit_to_string(source)))?;
    let options = spirv_options();
    naga::back::spv::write_vec(&module, &info, &options, None)
        .map_err(|e| format!("SPIR-V output failed: {e}"))
}

/// The fixed SPIR-V writer options (see the module documentation).
pub fn spirv_options() -> naga::back::spv::Options<'static> {
    naga::back::spv::Options {
        lang_version: (1, 0),
        flags: naga::back::spv::WriterFlags::empty(),
        force_loop_bounding: false,
        zero_initialize_workgroup_memory: naga::back::spv::ZeroInitializeWorkgroupMemoryMode::None,
        ray_query_initialization_tracking: false,
        trace_ray_argument_validation: false,
        emit_int_div_checks: false,
        ..naga::back::spv::Options::default()
    }
}

/// The argument of an `#include "file"` line, if the line is one.
fn include_target(line: &str) -> Option<Result<&str, String>> {
    let rest = line
        .trim_start()
        .strip_prefix('#')?
        .trim_start()
        .strip_prefix("include")?;
    if !rest.starts_with(|c: char| c.is_whitespace() || c == '"' || c == '<') {
        return None;
    }
    let rest = rest.trim();
    let (open, close) = match rest.chars().next() {
        Some('"') => ('"', '"'),
        Some('<') => ('<', '>'),
        _ => return Some(Err(format!("malformed include: {}", line.trim()))),
    };
    let inner = &rest[open.len_utf8()..];
    match inner.find(close) {
        Some(end) => Some(Ok(&inner[..end])),
        None => Some(Err(format!("malformed include: {}", line.trim()))),
    }
}

/// Whether a line enables an include extension (dropped: naga does not know them).
fn is_include_extension(line: &str) -> bool {
    let line = line.trim_start();
    let Some(rest) = line.strip_prefix('#') else {
        return false;
    };
    let Some(rest) = rest.trim_start().strip_prefix("extension") else {
        return false;
    };
    let name = rest.trim_start();
    name.starts_with("GL_GOOGLE_include_directive")
        || name.starts_with("GL_ARB_shading_language_include")
}

/// `path` with `.` components dropped and `..` components applied
/// lexically, so that one file reached as `a/../common.h` and as
/// `common.h` counts as one file for the include-once rule and for cycle
/// detection.
fn normalize(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push("..");
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// Resolves the includes of `path` textually, reading files with `read`;
/// includes are looked up beside the including file, in `glsl_root`, then in
/// `shared_roots`, in order.
pub fn preprocess(
    path: &Path,
    glsl_root: &Path,
    shared_roots: &[PathBuf],
    read: &dyn Fn(&Path) -> Result<String, String>,
) -> Result<String, String> {
    let mut out = String::new();
    let mut included = Vec::new();
    let mut stack = Vec::new();
    let roots = IncludeRoots {
        own: glsl_root,
        shared: shared_roots,
    };
    expand(
        &normalize(path),
        &roots,
        read,
        &mut out,
        &mut included,
        &mut stack,
    )?;
    Ok(out)
}

/// Where includes are looked up: beside the including file, then `own`,
/// then each of `shared`.
struct IncludeRoots<'a> {
    own: &'a Path,
    shared: &'a [PathBuf],
}

fn expand(
    path: &Path,
    roots: &IncludeRoots<'_>,
    read: &dyn Fn(&Path) -> Result<String, String>,
    out: &mut String,
    included: &mut Vec<PathBuf>,
    stack: &mut Vec<PathBuf>,
) -> Result<(), String> {
    if stack.iter().any(|p| p == path) || stack.len() >= MAX_INCLUDE_DEPTH {
        let chain: Vec<String> = stack
            .iter()
            .chain([&path.to_path_buf()])
            .map(|p| p.display().to_string())
            .collect();
        return Err(format!("include cycle: {}", chain.join(" -> ")));
    }
    let source = read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    included.push(path.to_path_buf());
    stack.push(path.to_path_buf());
    for line in source.lines() {
        if is_include_extension(line) {
            out.push('\n');
            continue;
        }
        match include_target(line) {
            None => {
                out.push_str(line);
                out.push('\n');
            }
            Some(Err(e)) => return Err(format!("{}: {e}", path.display())),
            Some(Ok(target)) => {
                let beside = normalize(&path.parent().unwrap_or(roots.own).join(target));
                let mut candidates = vec![beside, normalize(&roots.own.join(target))];
                candidates.extend(
                    roots
                        .shared
                        .iter()
                        .map(|root| normalize(&root.join(target))),
                );
                let found = candidates
                    .iter()
                    .find(|candidate| read(candidate).is_ok())
                    .cloned();
                let Some(found) = found else {
                    return Err(format!(
                        "{}: cannot find include \"{target}\"",
                        path.display()
                    ));
                };
                if stack.contains(&found) {
                    let chain: Vec<String> = stack
                        .iter()
                        .chain([&found])
                        .map(|p| p.display().to_string())
                        .collect();
                    return Err(format!("include cycle: {}", chain.join(" -> ")));
                }
                if !included.contains(&found) {
                    expand(&found, roots, read, out, included, stack)?;
                }
            }
        }
    }
    stack.pop();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn reader(files: &[(&str, &str)]) -> impl Fn(&Path) -> Result<String, String> + use<> {
        let files: HashMap<PathBuf, String> = files
            .iter()
            .map(|(name, text)| (PathBuf::from(name), (*text).to_owned()))
            .collect();
        move |path: &Path| {
            files
                .get(path)
                .cloned()
                .ok_or_else(|| "not found".to_owned())
        }
    }

    #[test]
    fn includes_resolve_beside_then_from_the_root_once() {
        let read = reader(&[
            (
                "/g/main.frag",
                "#version 450\n#extension GL_GOOGLE_include_directive : require\n#include \"a.glsl\"\n#include \"sub/b.glsl\"\nvoid main() {}\n",
            ),
            ("/g/a.glsl", "// a\n#include \"common.h\"\n"),
            (
                "/g/sub/b.glsl",
                "// b\n#include \"common.h\"\n#include \"local.h\"\n",
            ),
            ("/g/sub/local.h", "// local\n"),
            ("/g/common.h", "// common\n"),
        ]);
        let out = preprocess(Path::new("/g/main.frag"), Path::new("/g"), &[], &read).unwrap();
        assert_eq!(
            out,
            "#version 450\n\n// a\n// common\n// b\n// local\nvoid main() {}\n"
        );
    }

    /// After the crate's own root, includes are found in the shared roots, in
    /// order; the crate's own file wins over a shared one of the same name,
    /// and a shared file is included once however it is reached.
    #[test]
    fn includes_fall_back_to_the_shared_roots() {
        let read = reader(&[
            (
                "/c/glsl/main.frag",
                "#include \"cm/CM.glsl\"\n#include \"own.h\"\n#include \"cm/helpers.glsl\"\nvoid main() {}\n",
            ),
            ("/c/glsl/own.h", "// own\n"),
            ("/v/glsl/own.h", "// shared own\n"),
            ("/v/glsl/cm/CM.glsl", "// cm\n#include \"helpers.glsl\"\n"),
            ("/v/glsl/cm/helpers.glsl", "// helpers\n"),
        ]);
        let shared = [PathBuf::from("/v/glsl")];
        let out = preprocess(
            Path::new("/c/glsl/main.frag"),
            Path::new("/c/glsl"),
            &shared,
            &read,
        )
        .unwrap();
        assert_eq!(out, "// cm\n// helpers\n// own\nvoid main() {}\n");
        // Without the shared root the include is missing.
        let error = preprocess(
            Path::new("/c/glsl/main.frag"),
            Path::new("/c/glsl"),
            &[],
            &read,
        )
        .unwrap_err();
        assert!(
            error.contains("cannot find include \"cm/CM.glsl\""),
            "{error}"
        );
    }

    /// A header reached through `..` is the same file as the one reached
    /// directly: it is included once.
    #[test]
    fn includes_through_parent_directories_count_once() {
        let read = reader(&[
            (
                "/g/main.frag",
                "#include \"common.h\"\n#include \"sub/b.glsl\"\nvoid main() {}\n",
            ),
            (
                "/g/sub/b.glsl",
                "// b\n#include \"../common.h\"\n#include \"./../sub/../common.h\"\n",
            ),
            ("/g/common.h", "// common\n"),
        ]);
        let out = preprocess(Path::new("/g/main.frag"), Path::new("/g"), &[], &read).unwrap();
        assert_eq!(out, "// common\n// b\nvoid main() {}\n");
        let read = reader(&[("/g/sub/x.frag", "#include \"../sub/./x.frag\"\n")]);
        let error =
            preprocess(Path::new("/g/sub/x.frag"), Path::new("/g"), &[], &read).unwrap_err();
        assert!(error.contains("include cycle"), "{error}");
        assert_eq!(
            normalize(Path::new("/g/a/../b/./c.h")),
            PathBuf::from("/g/b/c.h")
        );
        assert_eq!(normalize(Path::new("/../a.h")), PathBuf::from("/a.h"));
        assert_eq!(
            normalize(Path::new("../a/../../b.h")),
            PathBuf::from("../../b.h")
        );
    }

    #[test]
    fn include_cycles_and_missing_files_are_errors() {
        let read = reader(&[
            ("/g/x.frag", "#include \"y.glsl\"\n"),
            ("/g/y.glsl", "#include \"x.frag\"\n"),
        ]);
        let error = preprocess(Path::new("/g/x.frag"), Path::new("/g"), &[], &read).unwrap_err();
        assert!(error.contains("include cycle"), "{error}");
        let read = reader(&[("/g/x.frag", "#include \"nope.glsl\"\n")]);
        let error = preprocess(Path::new("/g/x.frag"), Path::new("/g"), &[], &read).unwrap_err();
        assert!(
            error.contains("cannot find include \"nope.glsl\""),
            "{error}"
        );
        let read = reader(&[("/g/x.frag", "#include nope.glsl\n")]);
        assert!(
            preprocess(Path::new("/g/x.frag"), Path::new("/g"), &[], &read)
                .unwrap_err()
                .contains("malformed")
        );
    }

    #[test]
    fn include_lines_are_recognised() {
        assert_eq!(include_target("#include \"a.glsl\""), Some(Ok("a.glsl")));
        assert_eq!(include_target("  #  include <b.h>  "), Some(Ok("b.h")));
        assert_eq!(include_target("#included"), None);
        assert_eq!(include_target("// #include \"a\""), None);
        assert!(is_include_extension(
            "#extension GL_GOOGLE_include_directive : require"
        ));
        assert!(!is_include_extension(
            "#extension GL_EXT_samplerless_texture_functions : require"
        ));
    }

    #[test]
    fn compiles_a_fragment_shader() {
        let words = compile_source(
            "#version 450\nlayout(location = 0) out vec4 o;\nvoid main() { o = vec4(1.0, 0.0, 0.0, 1.0); }\n",
            naga::ShaderStage::Fragment,
        )
        .unwrap();
        assert_eq!(words[0], 0x0723_0203, "SPIR-V magic");
        assert_eq!(words[1], 0x0001_0000, "SPIR-V 1.0");
        let again = compile_source(
            "#version 450\nlayout(location = 0) out vec4 o;\nvoid main() { o = vec4(1.0, 0.0, 0.0, 1.0); }\n",
            naga::ShaderStage::Fragment,
        )
        .unwrap();
        assert_eq!(words, again, "the output is deterministic");
        assert!(
            compile_source(
                "#version 450\nvoid main() { undefined(); }\n",
                naga::ShaderStage::Fragment
            )
            .is_err()
        );
    }

    #[test]
    fn stages_by_extension() {
        assert_eq!(
            stage_of(Path::new("a/solid.frag")),
            Some(naga::ShaderStage::Fragment)
        );
        assert_eq!(
            stage_of(Path::new("fullscreen.vert")),
            Some(naga::ShaderStage::Vertex)
        );
        assert_eq!(
            stage_of(Path::new("x.comp")),
            Some(naga::ShaderStage::Compute)
        );
        assert_eq!(stage_of(Path::new("CM.glsl")), None);
        assert_eq!(
            spv_name(Path::new("cm/x.frag")),
            PathBuf::from("cm/x.frag.spv")
        );
    }

    /// The committed SPIR-V of every crate equals the output of its GLSL
    /// (`cargo xtask shaders --check`): fails when a shader was edited
    /// without running `cargo xtask shaders`.
    #[test]
    fn committed_spirv_is_current() {
        let report = process_workspace(&workspace_root(), Mode::Check).unwrap();
        assert!(
            report.problems.is_empty(),
            "run `cargo xtask shaders`:\n{}",
            report.problems.join("\n")
        );
    }
}
