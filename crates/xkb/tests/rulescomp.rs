// Ported from libxkbcommon 1.13.2 (MIT):
//   test/rulescomp.c (the cases that only need keymap compilation)
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the key-sequence checks of upstream (test_key_seq) need the state port's test helpers
// PORT: and are not part of this file; the cases below check that compilation from RMLVO
// PORT: succeeds or fails as upstream expects, and the number of layouts.

use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::{
    XKB_MAX_GROUPS, XKB_MAX_GROUPS_X11, xkb_keymap_new_from_names2, xkb_keymap_new_from_rmlvo,
    xkb_keymap_num_layouts,
};
use hyperwm_xkb::keymap_formats::*;
use hyperwm_xkb::rmlvo::*;
use hyperwm_xkb::*;

fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    let mut path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    assert!(xkb_context_include_path_append(&ctx, &path.to_string_lossy()) != 0);
    ctx
}

fn compile(
    ctx: &Rc<Context>,
    format: KeymapFormat,
    rules: &str,
    model: &str,
    layout: &str,
    variant: Option<&str>,
    options: Option<&str>,
) -> Option<Rc<hyperwm_xkb::keymap::Keymap>> {
    let rmlvo = RuleNames {
        rules: (!rules.is_empty()).then(|| rules.to_owned()),
        model: (!model.is_empty()).then(|| model.to_owned()),
        layout: (!layout.is_empty()).then(|| layout.to_owned()),
        variant: variant.filter(|v| !v.is_empty()).map(str::to_owned),
        options: options.filter(|o| !o.is_empty()).map(str::to_owned),
    };
    xkb_keymap_new_from_names2(ctx, Some(&rmlvo), format, XKB_KEYMAP_COMPILE_NO_FLAGS)
}

#[test]
fn test_extended_groups() {
    let ctx = test_get_context();
    let cz_us_ca_de_in = "cz,us,ca,de,in";
    let layouts_32 = format!("{0},{0},{0},cz,us", "cz,us,ca,de,in,cz,us,ca,de,in");
    let layouts_33 = format!("{layouts_32},ca");
    let tests = [
        // v1: 4 groups
        (XKB_KEYMAP_FORMAT_TEXT_V1, "cz,us,ca,de", XKB_MAX_GROUPS_X11),
        // v1: 5 groups, discard 1 group
        (
            XKB_KEYMAP_FORMAT_TEXT_V1,
            cz_us_ca_de_in,
            XKB_MAX_GROUPS_X11,
        ),
        // v2: 5 groups
        (
            XKB_KEYMAP_FORMAT_TEXT_V2,
            cz_us_ca_de_in,
            XKB_MAX_GROUPS_X11 + 1,
        ),
        // v2: 32 groups
        (
            XKB_KEYMAP_FORMAT_TEXT_V2,
            layouts_32.as_str(),
            XKB_MAX_GROUPS,
        ),
        // v2: 33 groups, discard 1 group
        (
            XKB_KEYMAP_FORMAT_TEXT_V2,
            layouts_33.as_str(),
            XKB_MAX_GROUPS,
        ),
    ];

    for (k, (format, layouts, num_layouts)) in tests.into_iter().enumerate() {
        eprintln!("------\n*** test_extended_groups: #{k} ***");
        let keymap =
            compile(&ctx, format, "evdev-modern", "pc105", layouts, None, None).expect("keymap");
        assert_eq!(xkb_keymap_num_layouts(&keymap), num_layouts);
    }
}

#[test]
fn test_rmlvo_failures_and_flags() {
    let ctx = test_get_context();

    // Unknown rules fail.
    assert!(
        compile(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            "does-not-exist",
            "",
            "",
            None,
            None
        )
        .is_none()
    );

    // Broken names fail.
    assert!(
        compile(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            "broken",
            "what-on-earth",
            "invalid",
            None,
            None
        )
        .is_none()
    );

    // 33 is not a legal group; make sure this is handled gracefully.
    assert!(
        compile(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V2,
            "evdev",
            "",
            "us:33",
            None,
            None
        )
        .is_some()
    );

    // Don't choke on missing values in RMLVO. Should just skip them.
    assert!(
        compile(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            "evdev",
            "",
            "us,,ca",
            None,
            Some("grp:alts_toggle")
        )
        .is_some()
    );

    // Test response to invalid flags.
    let rmlvo = RuleNames::default();
    assert!(
        xkb_keymap_new_from_names2(&ctx, Some(&rmlvo), XKB_KEYMAP_FORMAT_TEXT_V1, u32::MAX)
            .is_none()
    );
    assert!(
        xkb_keymap_new_from_names2(&ctx, Some(&rmlvo), XKB_KEYMAP_FORMAT_TEXT_V1, 5453).is_none()
    );

    // The same through the RMLVO builder.
    let mut builder = xkb_rmlvo_builder_new(
        &ctx,
        Some("evdev"),
        Some("pc105"),
        XKB_RMLVO_BUILDER_NO_FLAGS,
    )
    .unwrap();
    assert!(xkb_rmlvo_builder_append_layout(
        &mut builder,
        "us",
        None,
        None
    ));
    assert!(xkb_rmlvo_builder_append_layout(
        &mut builder,
        "ca",
        None,
        None
    ));
    let keymap = xkb_keymap_new_from_rmlvo(
        &builder,
        XKB_KEYMAP_FORMAT_TEXT_V1,
        XKB_KEYMAP_COMPILE_NO_FLAGS,
    )
    .expect("keymap");
    assert_eq!(xkb_keymap_num_layouts(&keymap), 2);
    let _ = (DEFAULT_INPUT_KEYMAP_FORMAT, DEFAULT_OUTPUT_KEYMAP_FORMAT);
}
