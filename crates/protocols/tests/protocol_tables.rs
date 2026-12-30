// HyperWM integration test.
//
// Checks the vendored protocol XML in `protocols/` against the bindings
// build.rs generates from it, on both sides: every interface the XML declares
// exists with the declared version, and its requests and events have the
// declared names, opcode order, wire signatures and argument interfaces. The
// expected values are read from the XML by the small tag scanner below, never
// from the scanner crate. A second group checks the vendoring itself: license
// texts, copyright blocks, and the absence of copyleft XML.

// The client runtime of the other tests is shared; this test uses part of it.
#![allow(dead_code)]

// The generated client code names its runtime `::hyperwm_wayland_client`;
// until that crate exists, this test crate plays it.
extern crate self as hyperwm_wayland_client;

#[path = "support/client_runtime.rs"]
mod client_runtime;

pub use client_runtime::{Args, Fixed, Interface, Message, Proxy, RawArgument, proxy};

/// The generated client side (`<OUT_DIR>/client/*.rs`).
pub mod client {
    include!(concat!(env!("OUT_DIR"), "/client_modules.rs"));
}

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use hyperwm_wayland_server::wrapper::Wrapper;

// ---------------------------------------------------------------------------
// A scanner for the tags of the protocol XML.
// ---------------------------------------------------------------------------

#[derive(Debug)]
struct Tag {
    name: String,
    attrs: BTreeMap<String, String>,
}

/// Every start tag of `text` in document order (comments, CDATA sections,
/// processing instructions and end tags skipped).
fn tags(text: &str) -> Vec<Tag> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &text[i..];
        if rest.starts_with("<!--") {
            i += rest.find("-->").expect("unterminated comment") + 3;
            continue;
        }
        if rest.starts_with("<![CDATA[") {
            i += rest.find("]]>").expect("unterminated CDATA") + 3;
            continue;
        }
        if rest.starts_with("<?") {
            i += rest.find("?>").expect("unterminated declaration") + 2;
            continue;
        }
        if rest.starts_with("</") {
            i += rest.find('>').expect("unterminated end tag") + 1;
            continue;
        }
        // A start tag: name, then attributes with quoted values.
        let mut j = i + 1;
        while j < bytes.len()
            && !bytes[j].is_ascii_whitespace()
            && bytes[j] != b'>'
            && bytes[j] != b'/'
        {
            j += 1;
        }
        let name = text[i + 1..j].to_owned();
        let mut attrs = BTreeMap::new();
        loop {
            while j < bytes.len() && (bytes[j].is_ascii_whitespace() || bytes[j] == b'/') {
                j += 1;
            }
            if bytes[j] == b'>' {
                j += 1;
                break;
            }
            let key_start = j;
            while bytes[j] != b'=' {
                j += 1;
            }
            let key = text[key_start..j].trim().to_owned();
            j += 1;
            let quote = bytes[j];
            assert!(
                quote == b'"' || quote == b'\'',
                "unquoted attribute {key} in <{name}>"
            );
            j += 1;
            let value_start = j;
            while bytes[j] != quote {
                j += 1;
            }
            attrs.insert(key, text[value_start..j].to_owned());
            j += 1;
        }
        out.push(Tag { name, attrs });
        i = j;
    }
    out
}

#[derive(Debug)]
struct XmlMessage {
    name: String,
    since: u32,
    /// One letter or more per wire argument (the libwayland signature without
    /// the `since` prefix).
    letters: String,
    /// The interface of every wire argument of `letters`.
    types: Vec<Option<String>>,
}

#[derive(Debug)]
struct XmlInterface {
    name: String,
    version: u32,
    requests: Vec<XmlMessage>,
    events: Vec<XmlMessage>,
}

fn parse_interfaces(text: &str) -> Vec<XmlInterface> {
    let mut out: Vec<XmlInterface> = Vec::new();
    let mut message: Option<(bool, XmlMessage)> = None;
    let flush = |out: &mut Vec<XmlInterface>, message: &mut Option<(bool, XmlMessage)>| {
        if let Some((is_request, m)) = message.take() {
            let interface = out.last_mut().expect("message outside an interface");
            if is_request {
                interface.requests.push(m);
            } else {
                interface.events.push(m);
            }
        }
    };
    for tag in tags(text) {
        match tag.name.as_str() {
            "interface" => {
                flush(&mut out, &mut message);
                out.push(XmlInterface {
                    name: tag.attrs["name"].clone(),
                    version: tag.attrs["version"].parse().expect("interface version"),
                    requests: Vec::new(),
                    events: Vec::new(),
                });
            }
            "request" | "event" => {
                flush(&mut out, &mut message);
                message = Some((
                    tag.name == "request",
                    XmlMessage {
                        name: tag.attrs["name"].clone(),
                        since: tag
                            .attrs
                            .get("since")
                            .map_or(1, |s| s.parse().expect("since")),
                        letters: String::new(),
                        types: Vec::new(),
                    },
                ));
            }
            "arg" => {
                // Only `arg` tags directly inside a message count; enum
                // entries are `entry` tags, so every `arg` belongs to the
                // message that is open.
                let (_, m) = message.as_mut().expect("arg outside a message");
                let interface = tag.attrs.get("interface").cloned();
                let nullable = tag.attrs.get("allow-null").is_some_and(|v| v == "true");
                match tag.attrs["type"].as_str() {
                    "int" => {
                        m.letters.push('i');
                        m.types.push(None);
                    }
                    "uint" => {
                        m.letters.push('u');
                        m.types.push(None);
                    }
                    "fixed" => {
                        m.letters.push('f');
                        m.types.push(None);
                    }
                    "string" => {
                        m.letters.push_str(if nullable { "?s" } else { "s" });
                        m.types.push(None);
                    }
                    "array" => {
                        m.letters.push('a');
                        m.types.push(None);
                    }
                    "fd" => {
                        m.letters.push('h');
                        m.types.push(None);
                    }
                    "object" => {
                        m.letters.push_str(if nullable { "?o" } else { "o" });
                        m.types.push(interface);
                    }
                    "new_id" => match interface {
                        Some(i) => {
                            m.letters.push('n');
                            m.types.push(Some(i));
                        }
                        None => {
                            // libwayland: an untyped new_id carries the
                            // interface name, its version and the id.
                            m.letters.push_str("sun");
                            m.types.extend([None, None, None]);
                        }
                    },
                    other => panic!("unknown argument type {other}"),
                }
            }
            _ => {}
        }
    }
    flush(&mut out, &mut message);
    out
}

// ---------------------------------------------------------------------------
// The vendored files.
// ---------------------------------------------------------------------------

fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn xml_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("read {}: {e}", dir.display()))
        .map(|e| e.expect("directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            xml_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "xml") {
            out.push(path);
        } else {
            panic!("{} is neither a directory nor an XML file", path.display());
        }
    }
}

fn vendored() -> Vec<PathBuf> {
    let mut files = Vec::new();
    xml_files(&crate_dir().join("protocols"), &mut files);
    files
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// The interfaces of every vendored XML, with the file they come from.
fn expected() -> Vec<(PathBuf, XmlInterface)> {
    let mut all = Vec::new();
    for file in vendored() {
        for interface in parse_interfaces(&read(&file)) {
            all.push((file.clone(), interface));
        }
    }
    all
}

// ---------------------------------------------------------------------------
// Table checks, shared by both sides (the client side uses the same
// `Interface` type).
// ---------------------------------------------------------------------------

fn check_messages(
    side: &str,
    interface: &str,
    kind: &str,
    actual: &[hyperwm_wayland_server::Message],
    expected: &[XmlMessage],
) {
    let names: Vec<_> = actual.iter().map(|m| m.name).collect();
    let want: Vec<_> = expected.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, want, "{side}: {kind}s of {interface}");
    for (m, x) in actual.iter().zip(expected) {
        let digits = m.signature.bytes().take_while(u8::is_ascii_digit).count();
        let since: u32 = if digits == 0 {
            1
        } else {
            m.signature[..digits].parse().unwrap()
        };
        assert_eq!(since, x.since, "{side}: since of {interface}.{}", x.name);
        assert_eq!(
            &m.signature[digits..],
            x.letters,
            "{side}: signature of {interface}.{}",
            x.name
        );
        let types: Vec<Option<&str>> = m.types.iter().map(|t| t.map(|i| i.name)).collect();
        let want: Vec<Option<&str>> = x.types.iter().map(|t| t.as_deref()).collect();
        assert_eq!(
            types, want,
            "{side}: argument interfaces of {interface}.{}",
            x.name
        );
    }
}

fn check_side(side: &str, registry: &[&hyperwm_wayland_server::Interface]) {
    let mut by_name = BTreeMap::new();
    for table in registry {
        assert!(
            by_name.insert(table.name, *table).is_none(),
            "{side}: {} listed twice",
            table.name
        );
    }
    let mut seen = BTreeSet::new();
    for (file, x) in expected() {
        let file = file
            .strip_prefix(crate_dir())
            .unwrap()
            .display()
            .to_string();
        assert!(
            seen.insert(x.name.clone()),
            "{} is declared by two XML files",
            x.name
        );
        let table = by_name
            .get(x.name.as_str())
            .unwrap_or_else(|| panic!("{side}: {} ({file}) has no generated table", x.name));
        assert_eq!(
            table.version, x.version,
            "{side}: version of {} ({file})",
            x.name
        );
        check_messages(side, &x.name, "request", table.requests, &x.requests);
        check_messages(side, &x.name, "event", table.events, &x.events);
    }
    let extra: Vec<_> = by_name.keys().filter(|n| !seen.contains(**n)).collect();
    assert!(
        extra.is_empty(),
        "{side}: tables without an XML interface: {extra:?}"
    );
}

#[test]
fn server_tables_match_the_xml() {
    check_side("server", hyperwm_protocols::INTERFACES);
}

#[test]
fn client_tables_match_the_xml() {
    check_side("client", client::INTERFACES);
}

/// The server and the client table of an interface agree on the wire (the
/// two sides are generated separately).
#[test]
fn both_sides_agree_on_the_wire() {
    let server = hyperwm_protocols::INTERFACES;
    let client = client::INTERFACES;
    assert_eq!(server.len(), client.len());
    for (s, c) in server.iter().zip(client) {
        assert_eq!(s.name, c.name);
        assert_eq!(s.version, c.version, "{}", s.name);
        for (a, b) in s
            .requests
            .iter()
            .chain(s.events)
            .zip(c.requests.iter().chain(c.events))
        {
            assert_eq!((a.name, a.signature), (b.name, b.signature), "{}", s.name);
        }
    }
}

/// The versions of the protocols the surface model and the shells rest on,
/// written out from the XML (`<interface name=... version=...>`).
#[test]
fn core_protocol_versions() {
    let table = |name: &str| {
        hyperwm_protocols::INTERFACES
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("no table for {name}"))
    };
    let expected: &[(&str, u32)] = &[
        ("wl_display", 1),
        ("wl_registry", 1),
        ("wl_callback", 1),
        ("wl_compositor", 7),
        ("wl_surface", 7),
        ("wl_region", 7),
        ("wl_buffer", 1),
        ("wl_shm", 3),
        ("wl_shm_pool", 3),
        ("wl_output", 4),
        ("wl_seat", 11),
        ("wl_pointer", 11),
        ("wl_keyboard", 11),
        ("wl_touch", 11),
        ("wl_data_device_manager", 4),
        ("wl_subcompositor", 1),
        ("wl_subsurface", 1),
        ("xdg_wm_base", 7),
        ("xdg_positioner", 7),
        ("xdg_surface", 7),
        ("xdg_toplevel", 7),
        ("xdg_popup", 7),
        ("zwlr_layer_shell_v1", 5),
        ("zwlr_layer_surface_v1", 5),
        ("zwp_linux_dmabuf_v1", 6),
        ("zwp_linux_buffer_params_v1", 6),
        ("zwp_linux_dmabuf_feedback_v1", 6),
        ("wp_linux_drm_syncobj_manager_v1", 1),
        ("wp_linux_drm_syncobj_surface_v1", 1),
        ("wp_linux_drm_syncobj_timeline_v1", 1),
        ("wp_viewporter", 1),
        ("wp_viewport", 1),
        ("wp_fractional_scale_manager_v1", 1),
        ("wp_fractional_scale_v1", 1),
        ("wp_presentation", 2),
        ("wp_presentation_feedback", 2),
    ];
    for (name, version) in expected {
        assert_eq!(table(name).version, *version, "{name}");
    }
}

/// The generated wrappers point at the same tables as the registry.
#[test]
fn wrappers_use_the_registry_tables() {
    use hyperwm_protocols::{
        fractional_scale_v1, linux_dmabuf_v1, linux_drm_syncobj_v1, presentation_time, viewporter,
        wlr_layer_shell_unstable_v1, xdg_shell,
    };
    let registered = |name: &str| -> *const hyperwm_wayland_server::Interface {
        *hyperwm_protocols::INTERFACES
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("no table for {name}"))
    };
    let points = |wrapper: &'static hyperwm_wayland_server::Interface, name: &str| {
        assert!(std::ptr::eq(wrapper, registered(name)), "{name}");
    };
    points(xdg_shell::XdgWmBase::INTERFACE, "xdg_wm_base");
    points(xdg_shell::XdgToplevel::INTERFACE, "xdg_toplevel");
    points(xdg_shell::XdgPopup::INTERFACE, "xdg_popup");
    points(
        wlr_layer_shell_unstable_v1::ZwlrLayerShellV1::INTERFACE,
        "zwlr_layer_shell_v1",
    );
    points(
        wlr_layer_shell_unstable_v1::ZwlrLayerSurfaceV1::INTERFACE,
        "zwlr_layer_surface_v1",
    );
    points(
        linux_dmabuf_v1::ZwpLinuxDmabufV1::INTERFACE,
        "zwp_linux_dmabuf_v1",
    );
    points(
        linux_dmabuf_v1::ZwpLinuxBufferParamsV1::INTERFACE,
        "zwp_linux_buffer_params_v1",
    );
    points(
        linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1::INTERFACE,
        "zwp_linux_dmabuf_feedback_v1",
    );
    points(
        linux_drm_syncobj_v1::WpLinuxDrmSyncobjManagerV1::INTERFACE,
        "wp_linux_drm_syncobj_manager_v1",
    );
    points(
        linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1::INTERFACE,
        "wp_linux_drm_syncobj_surface_v1",
    );
    points(
        linux_drm_syncobj_v1::WpLinuxDrmSyncobjTimelineV1::INTERFACE,
        "wp_linux_drm_syncobj_timeline_v1",
    );
    points(viewporter::WpViewporter::INTERFACE, "wp_viewporter");
    points(viewporter::WpViewport::INTERFACE, "wp_viewport");
    points(
        fractional_scale_v1::WpFractionalScaleManagerV1::INTERFACE,
        "wp_fractional_scale_manager_v1",
    );
    points(
        fractional_scale_v1::WpFractionalScaleV1::INTERFACE,
        "wp_fractional_scale_v1",
    );
    points(
        presentation_time::WpPresentation::INTERFACE,
        "wp_presentation",
    );
    points(
        presentation_time::WpPresentationFeedback::INTERFACE,
        "wp_presentation_feedback",
    );
}

/// Enum values the compositor code matches on, from the XML: error codes of
/// the shells and the layer-shell layers.
#[test]
fn enum_values_from_the_xml() {
    use hyperwm_protocols::{
        linux_drm_syncobj_v1, viewporter, wlr_layer_shell_unstable_v1, xdg_shell,
    };
    assert_eq!(u32::from(xdg_shell::XdgWmBaseError::DEFUNCT_SURFACES), 1);
    assert_eq!(u32::from(xdg_shell::XdgSurfaceError::NOT_CONSTRUCTED), 1);
    assert_eq!(
        u32::from(wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer::TOP),
        2
    );
    assert_eq!(
        u32::from(wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer::OVERLAY),
        3
    );
    assert_eq!(u32::from(viewporter::WpViewportError::NO_SURFACE), 3);
    assert_eq!(
        u32::from(linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::NO_BUFFER),
        3
    );
}

// ---------------------------------------------------------------------------
// The vendoring itself.
// ---------------------------------------------------------------------------

fn licenses_dir() -> PathBuf {
    crate_dir().join("../../LICENSES")
}

/// Every XML keeps a copyright block with a license, and none is copyleft.
#[test]
fn every_xml_has_a_permissive_license_block() {
    for file in vendored() {
        let text = read(&file);
        let name = file.display().to_string();
        let start = text
            .find("<copyright>")
            .unwrap_or_else(|| panic!("{name} has no copyright block"));
        let end = text[start..]
            .find("</copyright>")
            .unwrap_or_else(|| panic!("{name}: unterminated block"))
            + start;
        let block = &text[start..end];
        assert!(block.contains("Copyright"), "{name}: no copyright holder");
        assert!(
            block.contains("Permission is hereby granted")
                || block.contains("Permission to use, copy, modify, distribute, and sell")
                || block.contains("Redistribution and use in source and binary forms"),
            "{name}: the copyright block names no recognized permissive license"
        );
        for copyleft in [
            "GNU ",
            "General Public License",
            "Mozilla Public",
            "License-Identifier: GPL",
            "License-Identifier: LGPL",
            "License-Identifier: AGPL",
            "License-Identifier: MPL",
        ] {
            assert!(!text.contains(copyleft), "{name} mentions {copyleft}");
        }
    }
}

/// The license texts the crate documentation names exist, and every XML of
/// `bundled/` is named by exactly one of them.
#[test]
fn license_texts_exist() {
    let mut texts = Vec::new();
    for entry in fs::read_dir(licenses_dir()).expect("read LICENSES") {
        texts.push(read(&entry.expect("directory entry").path()));
    }
    for needle in [
        "Permission is hereby granted",
        "Redistribution and use in source and binary forms",
        "Permission to use, copy, modify, distribute, and sell",
    ] {
        assert!(
            texts.iter().any(|t| t.contains(needle)),
            "no license text contains {needle:?}"
        );
    }
    // The license texts name every XML of bundled/ they cover.
    let mut bundled = Vec::new();
    xml_files(&crate_dir().join("protocols/bundled"), &mut bundled);
    assert!(!bundled.is_empty());
    for file in bundled {
        let name = file.file_name().unwrap().to_str().unwrap();
        let hits = texts
            .iter()
            .filter(|t| t.contains(&format!("{name}:")))
            .count();
        assert_eq!(hits, 1, "{name} must be named by exactly one license file");
    }
}

/// The set of XML per origin.
#[test]
fn vendored_set_per_origin() {
    let count = |sub: &str| {
        let mut files = Vec::new();
        xml_files(&crate_dir().join("protocols").join(sub), &mut files);
        files.len()
    };
    assert_eq!(count("wayland"), 1);
    assert_eq!(count("wayland-protocols"), 42);
    assert_eq!(count("bundled"), 13);
    // The LGPL-licensed KDE description is not vendored; HyperWM's own
    // description replaces it.
    assert!(
        !crate_dir()
            .join("protocols/bundled/kde-server-decoration.xml")
            .exists()
    );
    // The nine HyperWM protocols plus the own KDE server decoration.
    assert_eq!(count("hyperwm"), 10);
    assert!(
        crate_dir()
            .join("protocols/hyperwm/kde-server-decoration.xml")
            .exists()
    );
    // No two files share a stem (the module name).
    let mut stems = BTreeSet::new();
    for file in vendored() {
        let stem = file.file_stem().unwrap().to_str().unwrap().to_owned();
        assert!(stems.insert(stem.clone()), "{stem} is vendored twice");
    }
}

/// HyperWM writes its own description of the KDE server decoration protocol
/// (`protocols/hyperwm/kde-server-decoration.xml`), so its tables are checked
/// against the protocol's wire format as clients and compositors generate it
/// from the original: interface names and versions, message order (the
/// opcodes), signatures, argument interfaces and enum values.
#[test]
fn kde_server_decoration_matches_the_wire_format() {
    use hyperwm_protocols::kde_server_decoration::{
        OrgKdeKwinServerDecorationManagerMode as ManagerMode,
        OrgKdeKwinServerDecorationMode as Mode,
    };

    let table = |name: &str| {
        hyperwm_protocols::INTERFACES
            .iter()
            .find(|i| i.name == name)
            .unwrap_or_else(|| panic!("no table for {name}"))
    };

    let manager = table("org_kde_kwin_server_decoration_manager");
    assert_eq!(manager.version, 1);
    let requests: Vec<_> = manager
        .requests
        .iter()
        .map(|m| (m.name, m.signature))
        .collect();
    assert_eq!(requests, [("create", "no")]);
    let events: Vec<_> = manager
        .events
        .iter()
        .map(|m| (m.name, m.signature))
        .collect();
    assert_eq!(events, [("default_mode", "u")]);
    let create_types: Vec<_> = manager.requests[0]
        .types
        .iter()
        .map(|t| t.map(|i| i.name))
        .collect();
    assert_eq!(
        create_types,
        [Some("org_kde_kwin_server_decoration"), Some("wl_surface")]
    );

    let decoration = table("org_kde_kwin_server_decoration");
    assert_eq!(decoration.version, 1);
    let requests: Vec<_> = decoration
        .requests
        .iter()
        .map(|m| (m.name, m.signature))
        .collect();
    assert_eq!(requests, [("release", ""), ("request_mode", "u")]);
    let events: Vec<_> = decoration
        .events
        .iter()
        .map(|m| (m.name, m.signature))
        .collect();
    assert_eq!(events, [("mode", "u")]);

    assert_eq!(
        (
            u32::from(ManagerMode::NONE),
            u32::from(ManagerMode::CLIENT),
            u32::from(ManagerMode::SERVER)
        ),
        (0, 1, 2)
    );
    assert_eq!(
        (
            u32::from(Mode::NONE),
            u32::from(Mode::CLIENT),
            u32::from(Mode::SERVER)
        ),
        (0, 1, 2)
    );
}
