// HyperWM build script.
//
// Generates the client bindings of the protocols the portal uses that
// hypertk-protocols does not vendor (hyperwm-global-shortcuts,
// hyperwm-toplevel-mapping, hyperwm-input-capture, hyperwm-toplevel-export,
// ext-workspace, hyperwm-workspace-image-capture-source) with
// hyperwm-scanner from HyperWM's vendored XML in crates/protocols/protocols,
// in one run so that they refer to each other; the interfaces they name from
// protocols hypertk-protocols has resolve to its modules. src/protocols.rs
// includes <OUT_DIR>/<module>.rs.

use std::path::PathBuf;

use hyperwm_scanner::{Generator, Side};

/// The generated protocols, relative to crates/protocols/protocols.
const PROTOCOLS: &[&str] = &[
    "hyperwm/hyperwm-global-shortcuts-v1.xml",
    "hyperwm/hyperwm-toplevel-mapping-v1.xml",
    "hyperwm/hyperwm-input-capture-v1.xml",
    "hyperwm/hyperwm-toplevel-export-v1.xml",
    "wayland-protocols/staging/ext-workspace-v1.xml",
    "hyperwm/hyperwm-workspace-image-capture-source-v1.xml",
];

/// Protocols hypertk-protocols generates: XML (for the interface names) and
/// the module the generated code refers to.
const EXTERNS: &[(&str, &str)] = &[
    ("wayland/wayland.xml", "::hypertk_protocols::wayland"),
    (
        "bundled/wlr-foreign-toplevel-management-unstable-v1.xml",
        "::hypertk_protocols::wlr_foreign_toplevel_management_unstable_v1",
    ),
    (
        "wayland-protocols/staging/ext-foreign-toplevel-list-v1.xml",
        "::hypertk_protocols::ext_foreign_toplevel_list_v1",
    ),
    (
        "wayland-protocols/staging/ext-image-capture-source-v1.xml",
        "::hypertk_protocols::ext_image_capture_source_v1",
    ),
];

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let xml_dir = manifest_dir.join("..").join("protocols").join("protocols");

    let mut generator = Generator::new()
        .side(Side::Client)
        .runtime_path("::hypertk_wayland_client")
        .inner_allow(false);
    for protocol in PROTOCOLS {
        let path = xml_dir.join(protocol);
        println!("cargo::rerun-if-changed={}", path.display());
        generator = generator.protocol(path);
    }
    for (xml, module) in EXTERNS {
        let path = xml_dir.join(xml);
        println!("cargo::rerun-if-changed={}", path.display());
        generator = generator.extern_protocol_file(path, module);
    }
    if let Err(e) = generator.write(&out_dir) {
        panic!("hyperwm-scanner failed: {e}");
    }
}
