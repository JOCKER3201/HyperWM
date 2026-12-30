// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Build script of hyperwm-protocols.
//
// Generates the bindings for every vendored XML in `protocols/` with
// hyperwm-scanner:
//   <OUT_DIR>/server/<module>.rs  included by src/lib.rs
//   <OUT_DIR>/client/<module>.rs  used by the tests until hyperwm-wayland-client
//                                 exists (generated against its default
//                                 runtime path `::hyperwm_wayland_client`)
//   <OUT_DIR>/server_modules.rs   one `pub mod` per protocol and the
//                                 `INTERFACES` registry, `include!`d by
//                                 src/lib.rs
//   <OUT_DIR>/client_modules.rs   the same for the client side, `include!`d by
//                                 the tests
//
// The module name is the XML file stem in snake case (`xdg-shell.xml` ->
// `xdg_shell`), as the scanner derives it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use hyperwm_scanner::{Generator, Side};

/// The vendored protocols as (origin, path below the crate), in dependency
/// order (one scanner run, so cross-file `types` resolve to sibling modules).
///
/// The origins:
///   `wayland`: the core protocol of libwayland.
///   `wayland-protocols`: the wayland-protocols collection (1.49).
///   `hyperwm`: protocol descriptions written for HyperWM, including its own
///     description of the KDE server decoration protocol.
///   `bundled`: further third-party protocol XML (wlroots, Purism, Mesa,
///     Vicinae and others); the license texts in LICENSES/ name the XML each
///     one covers.
///
/// The original `kde-server-decoration.xml` is licensed
/// LGPL-2.1-or-later, which docs/CONVENTIONS.md excludes (copyleft text is
/// never copied), so it is not vendored. `hyperwm/kde-server-decoration.xml`
/// is HyperWM's own description of the same protocol, under the project's
/// license: it shares only what clients depend on (the interface, message,
/// argument and enum names, their order, types, versions and values) and has
/// its own descriptions. It keeps the original file stem, so the module name
/// stays `kde_server_decoration`, and the original position in the list.
const PROTOCOLS: &[(&str, &str)] = &[
    ("wayland", "protocols/wayland/wayland.xml"),
    (
        "hyperwm",
        "protocols/hyperwm/hyperwm-global-shortcuts-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/text-input-unstable-v1.xml",
    ),
    (
        "bundled",
        "protocols/bundled/wlr-foreign-toplevel-management-unstable-v1.xml",
    ),
    (
        "hyperwm",
        "protocols/hyperwm/hyperwm-toplevel-export-v1.xml",
    ),
    (
        "bundled",
        "protocols/bundled/wlr-screencopy-unstable-v1.xml",
    ),
    (
        "bundled",
        "protocols/bundled/wlr-gamma-control-unstable-v1.xml",
    ),
    (
        "bundled",
        "protocols/bundled/wlr-output-power-management-unstable-v1.xml",
    ),
    (
        "bundled",
        "protocols/bundled/virtual-keyboard-unstable-v1.xml",
    ),
    (
        "bundled",
        "protocols/bundled/wlr-virtual-pointer-unstable-v1.xml",
    ),
    ("bundled", "protocols/bundled/input-method-unstable-v2.xml"),
    (
        "bundled",
        "protocols/bundled/wlr-output-management-unstable-v1.xml",
    ),
    ("hyperwm", "protocols/hyperwm/kde-server-decoration.xml"),
    ("bundled", "protocols/bundled/vicinae-hotkey-v1.xml"),
    ("bundled", "protocols/bundled/xx-hotkey-v1.xml"),
    (
        "bundled",
        "protocols/bundled/wlr-data-control-unstable-v1.xml",
    ),
    ("hyperwm", "protocols/hyperwm/hyperwm-focus-grab-v1.xml"),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/stable/xdg-shell.xml",
    ),
    (
        "bundled",
        "protocols/bundled/wlr-layer-shell-unstable-v1.xml",
    ),
    ("bundled", "protocols/bundled/wayland-drm.xml"),
    ("hyperwm", "protocols/hyperwm/hyperwm-ctm-control-v1.xml"),
    ("hyperwm", "protocols/hyperwm/hyperwm-surface-v1.xml"),
    ("hyperwm", "protocols/hyperwm/hyperwm-lock-notify-v1.xml"),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-foreign-toplevel-list-v1.xml",
    ),
    (
        "hyperwm",
        "protocols/hyperwm/hyperwm-toplevel-mapping-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-workspace-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-image-capture-source-v1.xml",
    ),
    (
        "hyperwm",
        "protocols/hyperwm/hyperwm-workspace-image-capture-source-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/tearing-control-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/fractional-scale-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/xdg-output-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/stable/tablet-v2.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/cursor-shape-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/idle-inhibit-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/relative-pointer-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/xdg-decoration-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/alpha-modifier-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/pointer-gestures-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/keyboard-shortcuts-inhibit-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/text-input-unstable-v3.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/pointer-constraints-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/xdg-foreign-unstable-v2.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/xdg-activation-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-idle-notify-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-session-lock-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/stable/presentation-time.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/unstable/primary-selection-unstable-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/xwayland-shell-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/stable/viewporter.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/stable/linux-dmabuf-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/drm-lease-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/linux-drm-syncobj-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/xdg-dialog-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/single-pixel-buffer-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/security-context-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/content-type-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/color-management-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/xdg-toplevel-tag-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/xdg-system-bell-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-data-control-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/pointer-warp-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/fifo-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/commit-timing-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-image-copy-capture-v1.xml",
    ),
    (
        "wayland-protocols",
        "protocols/wayland-protocols/staging/ext-background-effect-v1.xml",
    ),
    ("hyperwm", "protocols/hyperwm/hyperwm-input-capture-v1.xml"),
];

fn main() {
    let manifest_dir =
        PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    println!("cargo::rerun-if-changed=protocols");
    // hyperwm-test-client copies the client side from here.
    println!("cargo::metadata=out_dir={}", out_dir.display());

    for (side, dir) in [(Side::Server, "server"), (Side::Client, "client")] {
        let mut generator = Generator::new().side(side).inner_allow(false);
        for (_, protocol) in PROTOCOLS {
            let path = manifest_dir.join(protocol);
            println!("cargo::rerun-if-changed={}", path.display());
            generator = generator.protocol(path);
        }
        let target: &Path = &out_dir.join(dir);
        if let Err(e) = generator.write(target) {
            panic!("hyperwm-scanner failed for the {dir} side: {e}");
        }
        write_module_list(&manifest_dir, &out_dir, dir);
    }
}

/// `<out_dir>/<dir>_modules.rs`: the `pub mod` declarations. Generated files
/// carry no inner `#![allow]` (rejected inside `include!`), so the lint list
/// (`hyperwm_scanner::ALLOWED_LINTS`) sits on each module instead.
fn write_module_list(manifest_dir: &Path, out_dir: &Path, dir: &str) {
    let mut list = String::new();
    let mut registry = String::new();
    for (origin, protocol) in PROTOCOLS {
        let stem = Path::new(protocol)
            .file_stem()
            .and_then(|s| s.to_str())
            .expect("protocol file name");
        let module = hyperwm_scanner::names::module_name(stem);
        writeln!(
            list,
            "/// `{protocol}` ({origin}).\n\
             #[rustfmt::skip]\n\
             #[allow({lints})]\n\
             pub mod {module} {{\n    include!(concat!(env!(\"OUT_DIR\"), \"/{dir}/{module}.rs\"));\n}}\n",
            lints = hyperwm_scanner::ALLOWED_LINTS,
        )
        .expect("write to String");
        for interface in interface_names(&manifest_dir.join(protocol)) {
            writeln!(
                registry,
                "    &{module}::{},",
                hyperwm_scanner::names::table_name(&interface)
            )
            .expect("write to String");
        }
    }
    let runtime = if dir == "server" {
        "::hyperwm_wayland_server"
    } else {
        "::hyperwm_wayland_client"
    };
    write!(
        list,
        "/// The table of every interface of every vendored protocol, protocols in\n\
         /// dependency order and interfaces in XML order.\n\
         pub static INTERFACES: &[&{runtime}::Interface] = &[\n{registry}];\n"
    )
    .expect("write to String");
    let path = out_dir.join(format!("{dir}_modules.rs"));
    let unchanged = std::fs::read_to_string(&path).is_ok_and(|old| old == list);
    if !unchanged {
        std::fs::write(&path, list).unwrap_or_else(|e| panic!("write {}: {e}", path.display()));
    }
}

/// The names of the interfaces `xml` declares, in file order.
fn interface_names(xml: &Path) -> Vec<String> {
    let text =
        std::fs::read_to_string(xml).unwrap_or_else(|e| panic!("read {}: {e}", xml.display()));
    let file = xml.file_name().and_then(|n| n.to_str()).unwrap_or("?");
    let root = hyperwm_scanner::xml::parse(&text, file)
        .unwrap_or_else(|e| panic!("parse {}: {e}", xml.display()));
    root.children_named("interface")
        .filter_map(|i| i.attr("name").map(str::to_owned))
        .collect()
}
