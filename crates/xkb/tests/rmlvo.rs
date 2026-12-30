// Ported from libxkbcommon 1.13.2 (MIT):
//   src/rmlvo.c (builder API)
//   test/common.c (xkb_rules_names_to_rmlvo_builder)
// See LICENSES/libxkbcommon-MIT.txt.
//
// The builder is exercised against the rules resolver: resolving a builder must give the same
// KcCGST components as resolving the equivalent RMLVO names.

use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::XKB_MAX_GROUPS;
use hyperwm_xkb::rmlvo::*;
use hyperwm_xkb::utils_numbers::parse_dec_to_uint32_t;
use hyperwm_xkb::xkbcomp::rules::{
    ComponentNames, OPTIONS_GROUP_SPECIFIER_PREFIX, xkb_components_from_rmlvo_builder,
    xkb_components_from_rules_names,
};
use hyperwm_xkb::*;

fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    assert!(xkb_context_include_path_append(&ctx, &path.to_string_lossy()) != 0);
    ctx
}

/// `xkb_rules_names_to_rmlvo_builder` of test/common.c.
fn xkb_rules_names_to_rmlvo_builder(ctx: &Rc<Context>, names: &RuleNames) -> Option<RmlvoBuilder> {
    let mut rmlvo = xkb_rmlvo_builder_new(
        ctx,
        names.rules.as_deref(),
        names.model.as_deref(),
        XKB_RMLVO_BUILDER_NO_FLAGS,
    )?;

    // First parse options, and gather the layout-specific ones and
    // append the others to the builder
    let mut loptions: Vec<Vec<String>> = Vec::new();
    if let Some(options) = names.options.as_deref().filter(|o| !o.is_empty()) {
        let b = options.as_bytes();
        let mut o = 0;
        while o < b.len() {
            // Get option name
            let start = o;
            while o < b.len() && b[o] != b',' && b[o] != OPTIONS_GROUP_SPECIFIER_PREFIX {
                o += 1;
            }
            let option = String::from_utf8_lossy(&b[start..o]).into_owned();
            if option.len() >= 1024 {
                return None;
            }

            // Check if layout-specific option
            let mut layout: LayoutIndex = XKB_LAYOUT_INVALID;
            if o < b.len() && b[o] == OPTIONS_GROUP_SPECIFIER_PREFIX {
                o += 1;
                let count = parse_dec_to_uint32_t(&b[o..], &mut layout);
                if count > 0 && layout > 0 && layout <= XKB_MAX_GROUPS {
                    o += count as usize;
                    layout -= 1;
                } else {
                    layout = XKB_LAYOUT_INVALID;
                }
                let layout_index_end = o;
                while o < b.len() && b[o] != b',' {
                    o += 1;
                }
                if count <= 0 || layout_index_end != o {
                    layout = XKB_LAYOUT_INVALID;
                }
            }

            if layout != XKB_LAYOUT_INVALID {
                // Save as layout-specific option, to be added with layout
                if loptions.len() < layout as usize + 1 {
                    loptions.resize(layout as usize + 1, Vec::new());
                }
                loptions[layout as usize].push(option);
            } else if !xkb_rmlvo_builder_append_option(&mut rmlvo, Some(&option)) {
                // Append layout-agnostic option
                return None;
            }

            if o < b.len() && b[o] == b',' {
                o += 1;
            }
        }
    }

    if let Some(layouts) = names.layout.as_deref().filter(|l| !l.is_empty()) {
        // Process layout & variant together.
        // Ignore variants without corresponding layout.
        let variants = names.variant.as_deref().unwrap_or("");
        let mut variants = variants.split(',');
        for (layout_count, layout) in layouts.split(',').enumerate() {
            let variant = variants.next().unwrap_or("");

            // Get layout-specific options
            let opts: Vec<&str> = loptions
                .get(layout_count)
                .map(|v| v.iter().map(String::as_str).collect())
                .unwrap_or_default();

            if !xkb_rmlvo_builder_append_layout(&mut rmlvo, layout, Some(variant), Some(&opts)) {
                return None;
            }
        }
    }

    Some(rmlvo)
}

fn names(
    rules: &str,
    model: Option<&str>,
    layout: Option<&str>,
    variant: Option<&str>,
    options: Option<&str>,
) -> RuleNames {
    RuleNames {
        rules: Some(rules.to_owned()),
        model: model.map(str::to_owned),
        layout: layout.map(str::to_owned),
        variant: variant.map(str::to_owned),
        options: options.map(str::to_owned),
    }
}

#[test]
fn builder_and_names_resolve_alike() {
    let ctx = test_get_context();
    let cases = [
        names(
            "simple",
            Some("my_model"),
            Some("my_layout"),
            Some("my_variant"),
            Some("my_option"),
        ),
        names("index", Some(""), Some("br,al,cn,az"), Some(""), Some("")),
        names(
            "layout-specific-options",
            Some("pc104"),
            Some("l1"),
            None,
            Some("opt1,opt2,opt3,opt4,opt5,opt6,opt7"),
        ),
        names(
            "layout-specific-options",
            Some("pc104"),
            Some("l1,l2"),
            None,
            Some("opt1!1,opt2!2,opt3,opt4!1,opt5!2"),
        ),
        names(
            "layout-specific-options",
            Some("pc104"),
            Some("l1,l2"),
            None,
            Some("opt1!1,opt1!2,opt2!1,opt2!2"),
        ),
        names(
            "evdev-modern",
            Some("pc104"),
            Some("ca,br"),
            None,
            Some("misc:typo,misc:apl"),
        ),
        names(
            "evdev-modern",
            Some("pc104"),
            Some("gb,de"),
            Some(",neo"),
            None,
        ),
        names(
            "special_indices",
            None,
            Some("layout_a,layout_b,layout_c"),
            None,
            Some("option_3,option_2,option_1"),
        ),
        names(
            "special_indices",
            None,
            Some("layout_a,layout_b,layout_c,layout_d"),
            Some("extra,,,extra"),
            None,
        ),
        names("wildcard", Some(""), Some(",b"), Some(",2"), Some("")),
        names("partial", Some("m1"), Some("l1,l2"), None, Some("opt:a!1")),
    ];

    for (k, case) in cases.iter().enumerate() {
        let builder = xkb_rules_names_to_rmlvo_builder(&ctx, case).expect("builder");

        let mut from_names = ComponentNames::default();
        let mut explicit_names: LayoutIndex = 0;
        assert!(
            xkb_components_from_rules_names(&ctx, case, &mut from_names, Some(&mut explicit_names)),
            "#{k}"
        );

        let mut from_builder = ComponentNames::default();
        let mut explicit_builder: LayoutIndex = 0;
        assert!(
            xkb_components_from_rmlvo_builder(
                &builder,
                &mut from_builder,
                Some(&mut explicit_builder)
            ),
            "#{k}"
        );

        assert_eq!(from_names, from_builder, "#{k}");
        assert_eq!(explicit_names, explicit_builder, "#{k}");
    }
}

#[test]
fn builder_without_layouts_uses_defaults() {
    let ctx = test_get_context();
    let builder = xkb_rmlvo_builder_new(&ctx, Some("evdev"), None, XKB_RMLVO_BUILDER_NO_FLAGS)
        .expect("builder");

    let mut out = ComponentNames::default();
    let mut explicit: LayoutIndex = 0;
    assert!(xkb_components_from_rmlvo_builder(
        &builder,
        &mut out,
        Some(&mut explicit)
    ));
    assert_eq!(explicit, 1);
    assert!(
        out.symbols.as_deref().is_some_and(|s| s.contains("us")),
        "{out:?}"
    );
}

#[test]
fn builder_api() {
    let ctx = test_get_context();
    let mut builder = xkb_rmlvo_builder_new(
        &ctx,
        Some("evdev"),
        Some("pc105"),
        XKB_RMLVO_BUILDER_NO_FLAGS,
    )
    .expect("builder");

    // Options: duplicates of layout-agnostic options are ignored; None is refused.
    assert!(xkb_rmlvo_builder_append_option(
        &mut builder,
        Some("grp:alts_toggle")
    ));
    assert!(xkb_rmlvo_builder_append_option(
        &mut builder,
        Some("grp:alts_toggle")
    ));
    assert!(!xkb_rmlvo_builder_append_option(&mut builder, None));
    assert_eq!(builder.options.len(), 1);

    assert!(xkb_rmlvo_builder_append_layout(
        &mut builder,
        "us",
        None,
        None
    ));
    assert!(xkb_rmlvo_builder_append_layout(
        &mut builder,
        "ca",
        Some("multix"),
        Some(&["lv3:ralt_alt"])
    ));
    assert_eq!(builder.layouts.len(), 2);
    assert_eq!(builder.options.len(), 2);
    assert_eq!(builder.options[1].layout, 1);

    let rmlvo = xkb_rmlvo_builder_to_rules_names(&builder, 2048).expect("names");
    assert_eq!(rmlvo.rules.as_deref(), Some("evdev"));
    assert_eq!(rmlvo.model.as_deref(), Some("pc105"));
    assert_eq!(rmlvo.layout.as_deref(), Some("us,ca"));
    assert_eq!(rmlvo.variant.as_deref(), Some(",multix"));
    // NOTE: upstream writes the zero-based layout index after the `!` specifier.
    assert_eq!(
        rmlvo.options.as_deref(),
        Some("grp:alts_toggle,lv3:ralt_alt!1")
    );

    // Too small an output buffer fails like upstream.
    assert!(xkb_rmlvo_builder_to_rules_names(&builder, 8).is_none());

    // Reference counting is clone and drop.
    let copy = xkb_rmlvo_builder_ref(&builder);
    xkb_rmlvo_builder_unref(copy);

    // No more than XKB_MAX_GROUPS layouts.
    let mut full =
        xkb_rmlvo_builder_new(&ctx, None, None, XKB_RMLVO_BUILDER_NO_FLAGS).expect("builder");
    for _ in 0..XKB_MAX_GROUPS {
        assert!(xkb_rmlvo_builder_append_layout(&mut full, "us", None, None));
    }
    assert!(!xkb_rmlvo_builder_append_layout(
        &mut full, "us", None, None
    ));
}
