// HyperWM (vulkan-core): embeds every committed
// SPIR-V file under shaders/spv (written by `cargo xtask shaders`) into the
// crate, as a table for hyperwm_vulkan::shaders::spirv.

use std::path::{Path, PathBuf};

fn collect(dir: &Path, root: &Path, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            collect(&path, root, out);
        } else if path.extension().is_some_and(|ext| ext == "spv") {
            let relative = path.strip_prefix(root).expect("inside the root");
            let name = relative.with_extension("");
            let name = name
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            out.push((name, path));
        }
    }
}

fn main() {
    let manifest = PathBuf::from(
        std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"),
    );
    let spv = manifest.join("shaders").join("spv");
    println!("cargo::rerun-if-changed={}", spv.display());
    let mut shaders = Vec::new();
    collect(&spv, &spv, &mut shaders);
    let mut table = String::from(
        "/// Every embedded shader: its name (path below shaders/glsl) and SPIR-V bytes.\n\
         static EMBEDDED_SHADERS: [(&str, &[u8]); ",
    );
    table.push_str(&format!("{}] = [\n", shaders.len()));
    for (name, path) in &shaders {
        table.push_str(&format!(
            "    ({name:?}, include_bytes!({:?})),\n",
            path.display().to_string()
        ));
    }
    table.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"))
        .join("embedded_shaders.rs");
    std::fs::write(out, table).expect("OUT_DIR is writable");
}
