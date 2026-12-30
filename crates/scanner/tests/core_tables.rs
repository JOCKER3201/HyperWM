// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// docs/API.md section 6: the server core hand-writes the tables of
// `wl_display`, `wl_registry` and `wl_callback` in exactly the shape the
// scanner emits. This test derives the scanner's rows from wayland.xml and
// compares them field by field with the core's statics.

use std::fs;
use std::path::Path;

use hyperwm_scanner::{model, xml};
use hyperwm_wayland_server::Interface;
use hyperwm_wayland_server::protocol::{
    WL_CALLBACK_INTERFACE, WL_DISPLAY_INTERFACE, WL_REGISTRY_INTERFACE,
};

fn check(core: &Interface, expected: &model::Interface) {
    assert_eq!(core.name, expected.name);
    assert_eq!(core.version, expected.version, "{}: version", expected.name);
    for (label, rows, wanted) in [
        ("requests", core.requests, &expected.requests),
        ("events", core.events, &expected.events),
    ] {
        assert_eq!(
            rows.len(),
            wanted.len(),
            "{}: number of {label}",
            expected.name
        );
        for (row, function) in rows.iter().zip(wanted.iter()) {
            let at = format!("{}.{}", expected.name, function.name);
            assert_eq!(row.name, function.name, "{at}: name");
            assert_eq!(row.signature, function.signature(), "{at}: signature");
            let types = function.type_interfaces();
            assert_eq!(row.types.len(), types.len(), "{at}: number of types");
            for (core_type, wanted_type) in row.types.iter().zip(types) {
                assert_eq!(core_type.map(|i| i.name), wanted_type, "{at}: types");
            }
        }
    }
}

#[test]
fn core_tables_equal_the_scanner_rows() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protocols/wayland.xml");
    let text = fs::read_to_string(&path).unwrap();
    let root = xml::parse(&text, "wayland.xml").unwrap();
    let protocol = model::parse_protocol(&root, "wayland.xml", "wayland").unwrap();
    check(
        &WL_DISPLAY_INTERFACE,
        protocol.interface("wl_display").unwrap(),
    );
    check(
        &WL_REGISTRY_INTERFACE,
        protocol.interface("wl_registry").unwrap(),
    );
    check(
        &WL_CALLBACK_INTERFACE,
        protocol.interface("wl_callback").unwrap(),
    );
}
