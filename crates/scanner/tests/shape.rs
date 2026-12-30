// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// Spot checks of the generated text against docs/API.md sections 6 to 9,
// on `wl_surface` and the three core interfaces of `wayland.xml`.

use std::path::{Path, PathBuf};

use hyperwm_scanner::{Generator, Side};

fn protocols() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/protocols")
}

fn wayland(side: Side) -> String {
    let generated = Generator::new()
        .side(side)
        .protocol(protocols().join("wayland.xml"))
        .generate()
        .unwrap();
    generated.into_iter().next().unwrap().source
}

fn expect(source: &str, needles: &[&str]) {
    for needle in needles {
        assert!(
            source.contains(needle),
            "missing in generated code: {needle}"
        );
    }
}

#[test]
fn server_wl_surface_has_the_documented_shape() {
    let source = wayland(Side::Server);
    expect(
        &source,
        &[
            "pub static WL_SURFACE_INTERFACE: Interface = Interface {",
            "name: \"wl_surface\",",
            "Message { name: \"attach\", signature: \"?oii\", types: &[Some(&WL_BUFFER_INTERFACE), None, None] },",
            "Message { name: \"set_buffer_transform\", signature: \"2i\", types: &[None] },",
            "Message { name: \"enter\", signature: \"o\", types: &[Some(&WL_OUTPUT_INTERFACE)] },",
            "pub struct WlSurfaceError(pub u32);",
            "pub const INVALID_OFFSET: Self = Self(3);",
            "impl From<WlSurfaceError> for u32 {",
            "pub const _90: Self = Self(1);",
            "struct WlSurfaceRequests {",
            "attach: HandlerSlot<dyn Fn(&WlSurface, Option<&Resource>, i32, i32)>,",
            "set_buffer_transform: HandlerSlot<dyn Fn(&WlSurface, WlOutputTransform)>,",
            "pub struct WlSurface {",
            "base: WrapperBase<WlSurface>,",
            "impl Wrapper for WlSurface {",
            "const INTERFACE: &'static Interface = &WL_SURFACE_INTERFACE;",
            "let buffer = args.object();",
            "h(self, buffer.as_ref(), x, y)",
            "impl Object for WlSurface {",
            "self.base.destructor()",
            "pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlSurface> {",
            "pub fn from_resource(resource: &Resource) -> Sp<WlSurface> {",
            "pub fn set_on_destroy(&self, h: impl Fn(&WlSurface) + 'static) {",
            "pub fn set_data<T: 'static>(&self, data: T) {",
            "pub fn data<T: Clone + 'static>(&self) -> Option<T> {",
            "pub fn error(&self, code: impl Into<u32>, message: &str) {",
            "pub fn set_destroy(&self, h: impl Fn(&WlSurface) + 'static) {",
            "pub fn set_attach(&self, h: impl Fn(&WlSurface, Option<&Resource>, i32, i32) + 'static) {",
            "pub fn set_frame(&self, h: impl Fn(&WlSurface, u32) + 'static) {",
            "pub fn send_enter(&self, output: &WlOutput) {",
            "pub fn send_enter_raw(&self, output: &Resource) {",
            "pub fn send_preferred_buffer_scale(&self, factor: i32) {",
            "pub fn send_preferred_buffer_transform(&self, transform: WlOutputTransform) {",
        ],
    );
}

#[test]
fn server_core_interfaces_are_not_generated() {
    let source = wayland(Side::Server);
    expect(
        &source,
        &[
            "pub use ::hyperwm_wayland_server::protocol::{WL_DISPLAY_INTERFACE, WL_REGISTRY_INTERFACE, WL_CALLBACK_INTERFACE};",
            "pub struct WlCallback {",
            "const INTERFACE: &'static Interface = &WL_CALLBACK_INTERFACE;",
        ],
    );
    for absent in [
        "pub static WL_DISPLAY_INTERFACE",
        "pub static WL_REGISTRY_INTERFACE",
        "pub static WL_CALLBACK_INTERFACE",
        "pub struct WlDisplay {",
        "pub struct WlRegistry {",
    ] {
        assert!(
            !source.contains(absent),
            "unexpected in generated code: {absent}"
        );
    }
}

#[test]
fn client_wl_surface_has_the_documented_shape() {
    let source = wayland(Side::Client);
    expect(
        &source,
        &[
            "pub static WL_REGISTRY_INTERFACE: Interface = Interface {",
            "pub struct CcWlSurface {",
            "base: ProxyBase<CcWlSurface>,",
            "pub fn new(proxy: Proxy) -> Sp<CcWlSurface> {",
            "pub fn set_enter(&self, h: impl Fn(&CcWlSurface, Option<&Proxy>) + 'static) {",
            "pub fn set_preferred_buffer_scale(&self, h: impl Fn(&CcWlSurface, i32) + 'static) {",
            "pub fn send_destroy(&self) {",
            "pub fn send_attach(&self, buffer: Option<&CcWlBuffer>, x: i32, y: i32) {",
            "pub fn send_frame(&self) -> Option<Proxy> {",
            "pub fn send_bind(&self, name: u32, interface: &'static Interface, version: u32) -> Option<Proxy> {",
        ],
    );
}

#[test]
fn keywords_and_collisions() {
    let source = r#"<protocol name="demo"><interface name="demo_thing" version="2">
        <request name="move"><arg name="type" type="uint"/><arg name="ref" type="string" allow-null="true"/></request>
        <event name="ping"><arg name="serial" type="uint"/></event>
    </interface></protocol>"#;
    let generated = Generator::new()
        .protocol_source("demo.xml", source)
        .generate()
        .unwrap();
    let code = &generated[0].source;
    expect(
        code,
        &[
            "move_: HandlerSlot<dyn Fn(&DemoThing, u32, Option<&str>)>,",
            "let type_ = args.uint();",
            "let ref_ = args.string();",
            "pub fn set_move(&self, h: impl Fn(&DemoThing, u32, Option<&str>) + 'static) {",
        ],
    );

    let clash = r#"<protocol name="demo"><interface name="demo_thing" version="1">
        <request name="data"/></interface></protocol>"#;
    assert!(
        Generator::new()
            .protocol_source("demo.xml", clash)
            .generate()
            .is_err()
    );
}

#[test]
fn since_and_deprecated_since_become_doc_notes_and_signature_prefixes() {
    let source = r#"<protocol name="demo"><interface name="demo_thing" version="5">
        <request name="old" since="2" deprecated-since="4"><description summary="an old request">Body.</description></request>
        <enum name="kind" bitfield="true"><entry name="a" value="1" since="3"/><entry name="b" value="0x2" deprecated-since="5"/></enum>
    </interface></protocol>"#;
    let code = &Generator::new()
        .protocol_source("demo.xml", source)
        .generate()
        .unwrap()[0]
        .source;
    expect(
        code,
        &[
            "Message { name: \"old\", signature: \"2\", types: &[] },",
            "/// Since version 2.",
            "/// Deprecated since version 4.",
            "/// an old request",
            "pub const A: Self = Self(1);",
            "pub const B: Self = Self(2);",
            "impl std::ops::BitOr for DemoThingKind {",
            "pub const fn contains(self, other: Self) -> bool {",
        ],
    );
}

#[test]
fn modules_follow_the_xml_stem() {
    let source = r#"<protocol name="demo"><interface name="demo_thing" version="1"/></protocol>"#;
    let generated = Generator::new()
        .protocol_source("my-demo-unstable-v1.xml", source)
        .generate()
        .unwrap();
    assert_eq!(generated[0].module, "my_demo_unstable_v1");
    assert_eq!(generated[0].file_name, "my_demo_unstable_v1.rs");
    assert!(generated[0].source.starts_with("// Generated by hyperwm-scanner 0.0.1 from my-demo-unstable-v1.xml (server side). Do not edit.\n"));
}

#[test]
fn inner_allow_can_be_turned_off_for_include() {
    let source = r#"<protocol name="demo"><interface name="demo_thing" version="1"/></protocol>"#;
    let with = &Generator::new()
        .protocol_source("demo.xml", source)
        .generate()
        .unwrap()[0]
        .source;
    assert!(with.contains("#![allow(clippy::too_many_arguments, clippy::type_complexity, clippy::module_inception, dead_code)]"));
    let without = &Generator::new()
        .inner_allow(false)
        .protocol_source("demo.xml", source)
        .generate()
        .unwrap()[0]
        .source;
    assert!(!without.contains("#![allow"));
}
