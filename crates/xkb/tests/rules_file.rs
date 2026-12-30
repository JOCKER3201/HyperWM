// Ported from libxkbcommon 1.13.2 (MIT):
//   test/rules-file.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: only the private API (`xkb_components_from_rules_names`) is exercised; upstream also
// PORT: runs every case through the public `xkb_components_names_from_rules` of xkbcomp.c,
// PORT: which belongs to the compiler port.

use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::XKB_MAX_GROUPS;
use hyperwm_xkb::utils::{streq_not_null, streq_null};
use hyperwm_xkb::xkbcomp::rules::{
    ComponentNames, MAX_LAYOUT_INDEX_STR_LENGTH, xkb_components_from_rules_names,
};
use hyperwm_xkb::*;

#[derive(Default)]
struct TestData<'a> {
    /// Rules file
    rules: &'a str,

    // Input
    model: Option<&'a str>,
    layout: Option<&'a str>,
    variant: Option<&'a str>,
    options: Option<&'a str>,

    // Expected output
    keycodes: Option<&'a str>,
    types: Option<&'a str>,
    compat: Option<&'a str>,
    symbols: Option<&'a str>,
    geometry: Option<&'a str>,
    explicit_layouts: LayoutIndex,

    /// Or set this if `xkb_components_from_rules_names()` should fail.
    should_fail: bool,
}

fn data_path(rel: &str) -> String {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    path.push(rel);
    path.to_string_lossy().into_owned()
}

/// `test_get_context(CONTEXT_NO_FLAG)`.
fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    assert!(xkb_context_include_path_append(&ctx, &data_path("")) != 0);
    ctx
}

fn test_rules(ctx: &Rc<Context>, data: &TestData<'_>) -> bool {
    eprintln!(
        "\n\nChecking : {}\t{:?}\t{:?}\t{:?}\t{:?}",
        data.rules, data.model, data.layout, data.variant, data.options
    );

    let rmlvo = RuleNames {
        rules: Some(data.rules.to_owned()),
        model: data.model.map(str::to_owned),
        layout: data.layout.map(str::to_owned),
        variant: data.variant.map(str::to_owned),
        options: data.options.map(str::to_owned),
    };
    let mut kccgst = ComponentNames::default();
    let mut explicit_layouts: LayoutIndex = 0;

    if !xkb_components_from_rules_names(ctx, &rmlvo, &mut kccgst, Some(&mut explicit_layouts)) {
        eprintln!("Received : FAILURE");
        return data.should_fail;
    }
    eprintln!("Received : {kccgst:?} {explicit_layouts}");

    streq_not_null(kccgst.keycodes.as_deref(), data.keycodes)
        && streq_not_null(kccgst.types.as_deref(), data.types)
        && streq_not_null(kccgst.compatibility.as_deref(), data.compat)
        && streq_not_null(kccgst.symbols.as_deref(), data.symbols)
        && streq_null(kccgst.geometry.as_deref(), data.geometry)
        && explicit_layouts == data.explicit_layouts
}

fn run(ctx: &Rc<Context>, name: &str, tests: &[TestData<'_>]) {
    for (k, test) in tests.iter().enumerate() {
        eprintln!("------\n*** {name}: #{k} ***");
        assert!(test_rules(ctx, test), "{name}: #{k}");
    }
}

/// Layouts and symbols that exceed `XKB_MAX_GROUPS`.
fn too_much() -> (String, String) {
    let mut layouts = String::new();
    for l in 0..=XKB_MAX_GROUPS {
        layouts.push_str(&format!("x{},", l + 1));
    }
    layouts.pop();
    let mut symbols = String::new();
    for l in 0..XKB_MAX_GROUPS {
        symbols.push_str(&format!("x:{}+", l + 1));
    }
    symbols.pop();
    (layouts, symbols)
}

#[test]
fn test_encodings() {
    let ctx = test_get_context();

    let tests = [
        TestData {
            rules: "utf-8_with_bom",
            model: Some("my_model"),
            layout: Some("my_layout"),
            variant: Some("my_variant"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat|some:compat"),
            symbols: Some("my_symbols+extra_variant"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "utf-16le_with_bom",
            model: Some("my_model"),
            layout: Some("my_layout"),
            variant: Some("my_variant"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat|some:compat"),
            symbols: Some("my_symbols+extra_variant"),
            explicit_layouts: 1,
            should_fail: true,
            ..TestData::default()
        },
        TestData {
            rules: "utf-16be_with_bom",
            model: Some("my_model"),
            layout: Some("my_layout"),
            variant: Some("my_variant"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat|some:compat"),
            symbols: Some("my_symbols+extra_variant"),
            explicit_layouts: 1,
            should_fail: true,
            ..TestData::default()
        },
        TestData {
            rules: "utf-32be",
            model: Some("my_model"),
            layout: Some("my_layout"),
            variant: Some("my_variant"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat|some:compat"),
            symbols: Some("my_symbols+extra_variant"),
            explicit_layouts: 1,
            should_fail: true,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_encodings", &tests);
}

/// Only parse strict decimal groups
#[test]
fn test_strict_decimal_groups() {
    let ctx = test_get_context();

    let tests = [
        TestData {
            rules: "invalid-group-index",
            model: Some("my_model"),
            layout: Some("1,2"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("default_symbols+default_symbols:2"),
            explicit_layouts: 2,
            should_fail: true,
            ..TestData::default()
        },
        TestData {
            rules: "invalid-group-qualifier",
            model: Some("my_model"),
            layout: Some("1,2"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("default_symbols+default_symbols:+2"),
            explicit_layouts: 1,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_strict_decimal_groups", &tests);
}

#[test]
fn test_simple() {
    let ctx = test_get_context();

    let tests = [
        TestData {
            rules: "simple",
            model: Some("my_model"),
            layout: Some("my_layout"),
            variant: Some("my_variant"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat|some:compat"),
            symbols: Some("my_symbols+extra_variant"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "simple",
            model: Some(""),
            layout: Some("foo"),
            variant: Some(""),
            options: Some(""),
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("default_symbols"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "groups",
            model: Some("pc104"),
            layout: Some("foo"),
            variant: Some(""),
            options: Some(""),
            keycodes: Some("something(pc104)"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("default_symbols"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "groups",
            model: Some("foo"),
            layout: Some("ar"),
            variant: Some("bar"),
            options: Some(""),
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("my_symbols+(bar)"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "simple",
            model: None,
            layout: Some("my_layout,second_layout"),
            variant: Some("my_variant"),
            options: Some("my_option"),
            should_fail: true,
            ..TestData::default()
        },
        TestData {
            rules: "index",
            model: Some(""),
            layout: Some("br,al,cn,az"),
            variant: Some(""),
            options: Some("some:opt"),
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("default_symbols+extra:1+extra:2+extra:3+extra:4"),
            explicit_layouts: 4,
            ..TestData::default()
        },
        TestData {
            rules: "multiple-options",
            model: Some("my_model"),
            layout: Some("my_layout"),
            variant: Some("my_variant"),
            options: Some("option3,option1,colon:opt,option11"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat+some:compat+group(bla)"),
            symbols: Some("my_symbols+extra_variant+compose(foo)+keypad(bar)+altwin(menu)"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "merge-mode-replace",
            model: Some("my_model"),
            layout: Some("us,de"),
            variant: Some(""),
            options: Some("replace:first"),
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+us+de:2^level3(ralt_alt)|empty"),
            explicit_layouts: 2,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_simple", &tests);
}

#[test]
fn test_wild_card() {
    let ctx = test_get_context();

    let tests = [
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some("a"),
            variant: Some("1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+a(1)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "wildcard",
            model: Some(""),
            layout: Some("a"),
            variant: Some("1"),
            options: Some(""),
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+a(1)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "wildcard",
            model: Some(""),
            layout: Some("a,"),
            variant: Some("1,"),
            options: Some(""),
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+a(1)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "wildcard",
            model: Some(""),
            layout: Some(",b"),
            variant: Some(",2"),
            options: Some(""),
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("+b(2):2"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "wildcard",
            model: Some(""),
            layout: Some("a,b"),
            variant: Some("1,"),
            options: Some(""),
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+a(1)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "wildcard",
            model: Some(""),
            layout: Some("a,b"),
            variant: Some(",2"),
            options: Some(""),
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("+b(2):2"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: None,
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some(""),
            variant: Some(""),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: None,
            variant: Some("1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some(""),
            variant: Some("1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some(","),
            variant: Some("1,2"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some("a"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some("a"),
            variant: Some(""),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some("a,b"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some("a,b"),
            variant: Some(""),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: true,
        },
        TestData {
            rules: "wildcard",
            model: None,
            layout: Some("a,b"),
            variant: Some(","),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(""),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: true,
        },
    ];
    run(&ctx, "test_wild_card", &tests);
}

#[test]
fn test_extended_wilcards() {
    let ctx = test_get_context();

    let tests = [
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l1"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l10:1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l1"),
            variant: Some("v1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l20:1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l1"),
            variant: Some("v2"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l30(v2):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l2"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l2:1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l2"),
            variant: Some("v1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l40(v1):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l2"),
            variant: Some("v2"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l40(v2):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l3"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l50:1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l3"),
            variant: Some("v1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l50(v1):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l3"),
            variant: Some("v2"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l50(v2):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l4"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l4:1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l4"),
            variant: Some("v1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l4(v1):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l4"),
            variant: Some("v2"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l4(v20):1"),
            explicit_layouts: 1,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l1,l1,l1,l2"),
            variant: Some(",v1,v2,"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l10:1+l20:2+l30(v2):3+l2:4"),
            explicit_layouts: 4,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l2,l2,l3,l3"),
            variant: Some("v1,v2,,v1"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l40(v1):1+l40(v2):2+l50:3+l50(v1):4"),
            explicit_layouts: 4,
            should_fail: false,
            ..TestData::default()
        },
        TestData {
            rules: "extended-wild-cards",
            model: None,
            layout: Some("l3,l4,l4,l4"),
            variant: Some("v2,,v1,v2"),
            options: None,
            keycodes: Some("evdev"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+l50(v2):1+l4:2+l4(v1):3+l4(v20):4"),
            explicit_layouts: 4,
            should_fail: false,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_extended_wilcards", &tests);
}

#[test]
fn test_layout_index_ranges() {
    let ctx = test_get_context();
    let (too_much_layouts, too_much_symbols) = too_much();
    let (too_much_layouts, too_much_symbols) =
        (too_much_layouts.as_str(), too_much_symbols.as_str());
    let tests = [
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_a"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("A"),
            geometry: None,
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_e"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("E+layout_e"),
            geometry: None,
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("a"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a"),
            geometry: None,
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("a"),
            variant: Some("1"),
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a(1)"),
            geometry: None,
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_c"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("C:1+z:1"),
            geometry: None,
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_d"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("D"),
            geometry: None,
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("a,b"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a+b:2"),
            geometry: None,
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("a,b"),
            variant: Some(",c"),
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a+b(c):2"),
            geometry: None,
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_e,layout_a"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("e:1+x:2"),
            geometry: None,
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_a,layout_b,layout_c,layout_d"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a:1+y:2+layout_c:3+layout_d:4+z:3"),
            geometry: None,
            explicit_layouts: 4,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_a,layout_b,layout_c,layout_d"),
            variant: Some("extra,,,extra"),
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a:1+y:2+layout_c:3+layout_d(extra):4+z:3+foo:1|bar:1+foo:4|bar:4"),
            geometry: None,
            explicit_layouts: 4,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_a,layout_b,layout_c,layout_d,layout_e"),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a:1+y:2+layout_c:3+layout_d:4+layout_e:5+z:3"),
            geometry: None,
            explicit_layouts: 5,
            should_fail: false,
        },
        TestData {
            rules: "special_indices",
            model: None,
            layout: Some("layout_a,layout_b,layout_c"),
            variant: None,
            options: Some("option_3,option_2,option_1"),
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some("a:1+y:2+layout_c:3+z:3+III:2+JJJ:2+HHH:3+KKK:3+LLL+OOO:2+MMM:3+NNN:3"),
            geometry: None,
            explicit_layouts: 3,
            should_fail: false,
        },
        TestData {
            rules: "special_indices-limit",
            model: None,
            layout: Some(too_much_layouts),
            variant: None,
            options: None,
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some(too_much_symbols),
            geometry: None,
            explicit_layouts: 32,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("ar"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+ara+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("ben"),
            variant: Some("probhat"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+in(ben_probhat)+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("ataritt"),
            layout: Some("es"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("xfree68_vndr/ataritt(us)+es+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("ataritt"),
            layout: Some("jp"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete+japan"),
            symbols: Some("xfree68_vndr/ataritt(us)+jp+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("olpc"),
            layout: Some("us"),
            variant: None,
            options: None,
            keycodes: Some("evdev+olpc(olpc)+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("olpc"),
            symbols: Some("olpc+us(olpc)+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("olpc"),
            layout: Some("jp"),
            variant: None,
            options: None,
            keycodes: Some("evdev+olpc(olpc)+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete+japan"),
            symbols: Some("olpc+jp+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("jp"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete+japan"),
            symbols: Some("pc+jp+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("jp"),
            variant: Some("xxx"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete+japan"),
            symbols: Some("pc+jp(xxx)+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("es"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+es+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("es"),
            variant: Some("xxx"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+es(xxx)+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("de"),
            variant: Some("neo"),
            options: None,
            keycodes: Some("evdev+aliases(qwertz)"),
            types: Some("complete"),
            compat: Some(
                "complete+caps(caps_lock):1+misc(assign_shift_left_action):1+level5(level5_lock):1",
            ),
            symbols: Some("pc+de(neo)+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("br"),
            variant: None,
            options: Some("misc:typo,misc:apl"),
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+br+inet(evdev)+apl(level3):1+typo(base):1"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 1,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("ar,pt"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+ara+pt:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("pt,ar"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+pt+ara:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("ben,gb"),
            variant: Some("probhat,"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+in(ben_probhat)+gb:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("gb,ben"),
            variant: Some(",probhat"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+gb+in(ben):2+in(ben_probhat):2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("whatever"),
            layout: Some("ben,ar"),
            variant: Some("probhat,"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+in(ben_probhat)+ara:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("ataritt"),
            layout: Some("jp,es"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+jp+es:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("ataritt"),
            layout: Some("es,jp"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+es+jp:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("olpc"),
            layout: Some("jp,es"),
            variant: None,
            options: None,
            keycodes: Some("evdev+olpc(olpc)+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+jp+es:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("olpc"),
            layout: Some("es,jp"),
            variant: None,
            options: None,
            keycodes: Some("evdev+olpc(olpc)+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+es+jp:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("jp,es"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+jp+es:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("jp,es"),
            variant: Some("xxx,yyy"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+jp(xxx)+es(yyy):2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("latin,jp"),
            variant: None,
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+latin+jp:2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("latin,jp"),
            variant: Some("xxx,yyy"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some("pc+latin(xxx)+jp(yyy):2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("gb,de"),
            variant: Some(",neo"),
            options: None,
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some(
                "complete+caps(caps_lock):2+misc(assign_shift_left_action):2+level5(level5_lock):2",
            ),
            symbols: Some("pc+gb+de(neo):2+inet(evdev)"),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
        TestData {
            rules: "evdev-modern",
            model: Some("pc104"),
            layout: Some("ca,br"),
            variant: None,
            options: Some("misc:typo,misc:apl"),
            keycodes: Some("evdev+aliases(qwerty)"),
            types: Some("complete"),
            compat: Some("complete"),
            symbols: Some(
                "pc+ca+br:2+inet(evdev)+apl(level3):1+apl(level3):2+typo(base):1+typo(base):2",
            ),
            geometry: Some("pc(pc104)"),
            explicit_layouts: 2,
            should_fail: false,
        },
    ];
    run(&ctx, "test_layout_index_ranges", &tests);
}

#[test]
fn test_extended_layout_indices() {
    let ctx = test_get_context();
    let mut layouts = String::new();
    for l in 0..XKB_MAX_GROUPS {
        layouts.push_str(&format!("x{},", l + 1));
    }
    layouts.pop();

    let mut symbols = String::from("pc+x1+");
    for l in 1..XKB_MAX_GROUPS {
        symbols.push_str(&format!("x{}:{}+", l + 1, l + 1));
    }
    symbols.pop();
    symbols.push_str("+inet(evdev)");
    assert!(layouts.len() < (2 + MAX_LAYOUT_INDEX_STR_LENGTH) * XKB_MAX_GROUPS as usize);

    let test = TestData {
        rules: "evdev-modern",
        model: Some("pc104"),
        layout: Some(&layouts),
        variant: Some(""),
        options: Some(""),
        keycodes: Some("evdev+aliases(qwerty)"),
        compat: Some("complete"),
        types: Some("complete"),
        symbols: Some(&symbols),
        geometry: Some("pc(pc104)"),
        explicit_layouts: XKB_MAX_GROUPS,
        ..TestData::default()
    };
    assert!(test_rules(&ctx, &test));
}

#[test]
fn test_all_qualifier() {
    let ctx = test_get_context();
    let (too_much_layouts, too_much_symbols) = too_much();
    let (too_much_layouts, too_much_symbols) =
        (too_much_layouts.as_str(), too_much_symbols.as_str());
    let tests = [
        TestData {
            rules: "all_qualifier",
            model: Some("my_model"),
            layout: Some("layout_a,layout_b,layout_a,layout_b,layout_c"),
            variant: Some(""),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat"),
            symbols: Some(
                "symbols_a:1+symbols_b:2+symbols_a:3+symbols_b:4+symbols_c:5+extra_option:1+extra_option:2+extra_option:3+extra_option:4+extra_option:5",
            ),
            explicit_layouts: 5,
            ..TestData::default()
        },
        TestData {
            rules: "all_qualifier",
            model: Some("my_model"),
            layout: Some("layout_x,layout_a,layout_b,layout_c,layout_d"),
            variant: Some(""),
            options: Some(""),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat"),
            symbols: Some(
                "base:1+base:2+base:3+base:4+base:5+symbols_a:2+symbols_b:3+default_symbols:4+default_symbols:5",
            ),
            explicit_layouts: 5,
            ..TestData::default()
        },
        TestData {
            rules: "all_qualifier-limit",
            model: Some("my_model"),
            layout: Some(too_much_layouts),
            variant: Some(""),
            options: Some(""),
            keycodes: Some("default_keycodes"),
            types: Some("default_types"),
            compat: Some("default_compat"),
            symbols: Some(too_much_symbols),
            explicit_layouts: XKB_MAX_GROUPS,
            ..TestData::default()
        },
        TestData {
            rules: "all_qualifier",
            model: Some("my_model"),
            layout: Some("layout_a,layout_b,layout_a,layout_b,layout_c"),
            variant: Some("extra1,,,,"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat"),
            symbols: Some(
                "symbols_a:1+symbols_b:2+symbols_a:3+symbols_b:4+symbols_c:5+extra_symbols:1+extra_symbols:2+extra_symbols:3+extra_symbols:4+extra_symbols:5+extra_option:1+extra_option:2+extra_option:3+extra_option:4+extra_option:5",
            ),
            explicit_layouts: 5,
            ..TestData::default()
        },
        TestData {
            rules: "all_qualifier",
            model: Some("my_model"),
            layout: Some("layout_a,layout_b,layout_a,layout_b,layout_c"),
            variant: Some("extra2,,extra3,,"),
            options: Some("my_option"),
            keycodes: Some("my_keycodes"),
            types: Some("my_types"),
            compat: Some("my_compat"),
            symbols: Some(
                "symbols_a:1+symbols_b:2+symbols_a:3+symbols_b:4+symbols_c:5+extra_symbols1:1+extra_symbols2:1+extra_symbols2:2+extra_symbols2:3+extra_symbols2:4+extra_symbols2:5+extra_symbols2:1+extra_symbols2:2+extra_symbols2:3+extra_symbols2:4+extra_symbols2:5+extra_symbols1:3+extra_option:1+extra_option:2+extra_option:3+extra_option:4+extra_option:5",
            ),
            explicit_layouts: 5,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_all_qualifier", &tests);
}

#[test]
fn test_layout_specific_options() {
    let ctx = test_get_context();

    let tests = [
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1"),
            variant: None,
            options: Some("opt1,opt2,opt3,opt4,opt5,opt6,opt7"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+s1:1+s3:1+s7"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l2"),
            variant: None,
            options: Some("opt1,opt2,opt3,opt4,opt5,opt6,opt7"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l2:1+s1:1+s2:1+s3:1+s4:1+s7"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1"),
            variant: None,
            options: Some("opt1!,opt2!1x,opt3!x,opt4!x1,opt5!!,opt6!+,opt7!|"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+s1:1+s3:1+s7"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1"),
            variant: None,
            options: Some("opt1!1,opt2!1,opt3!1,opt4!1,opt5!1,opt6!1,opt7!1"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+s1:1+s3:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l2"),
            variant: None,
            options: Some("opt1!1,opt2!1,opt3!1,opt4!1,opt5!1,opt6!1,opt7!1"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l2:1+s1:1+s2:1+s3:1+s4:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1"),
            variant: None,
            options: Some("opt1!2,opt2!2,opt3!2,opt4!2,opt5!2,opt6!2,opt7!2"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l2"),
            variant: None,
            options: Some("opt1!2,opt2!2,opt3!2,opt4!2,opt5!2,opt6!2,opt7!2"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l2:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt1,opt2,opt3,opt4,opt5,opt6,opt7"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2+s1:1+s3:1+s3:2+s4:2+s5:1+s6:2+s7"),
            explicit_layouts: 2,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt1!3,opt2!3,opt3!3,opt4!3,opt5!3,opt6!3,opt7!3"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2"),
            explicit_layouts: 2,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt1!1,opt2!1,opt3!1,opt4!1,opt5!1,opt6!1,opt7!1"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2+s1:1+s3:1+s5:1"),
            explicit_layouts: 2,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt1!2,opt2!2,opt3!2,opt4!2,opt5!2,opt6!2,opt7!2"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2+s3:2+s4:2+s6:2"),
            explicit_layouts: 2,
            ..TestData::default()
        },
        TestData {
            rules: "layout-specific-options",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some(
                "opt1!1,opt1!2,opt2!1,opt2!2,opt3!1,opt3!2,opt4!1,opt4!2,opt5!1,opt5!2,opt6!1,opt6!2,opt7!1,opt7!2",
            ),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2+s1:1+s3:1+s3:2+s4:2+s5:1+s6:2"),
            explicit_layouts: 2,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_layout_specific_options", &tests);
}

#[test]
fn test_partial_rules() {
    // 1 include path
    let ctx = test_get_context();
    let tests_1 = [
        TestData {
            rules: "partial",
            model: Some("pc104"),
            layout: Some("l1"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "partial",
            model: Some("m1"),
            layout: Some("l1"),
            variant: None,
            options: None,
            keycodes: Some("m1"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("m1+l1:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "partial",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt:a!1"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2+extra:2+a:1"),
            explicit_layouts: 2,
            ..TestData::default()
        },
        TestData {
            rules: "partial",
            model: Some("m1"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt:a!1"),
            keycodes: Some("m1"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("m1+l1:1+l2:2+extra:2+a:1"),
            explicit_layouts: 2,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_partial_rules (1 include path)", &tests_1);

    // 2 include paths
    let ctx = test_get_context();
    assert!(xkb_context_include_path_append(&ctx, &data_path("extra")) != 0);
    let tests_2 = [
        TestData {
            rules: "partial",
            model: Some("pc104"),
            layout: Some("l1"),
            variant: None,
            options: None,
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "partial",
            model: Some("m1"),
            layout: Some("l1"),
            variant: None,
            options: None,
            keycodes: Some("m1+m1-ter"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("m1+l1:1"),
            explicit_layouts: 1,
            ..TestData::default()
        },
        TestData {
            rules: "partial",
            model: Some("pc104"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt:a!1"),
            keycodes: Some("evdev"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("pc+l1:1+l2:2+extra:2+a:1+extra-bis:2+a-bis:1"),
            explicit_layouts: 2,
            ..TestData::default()
        },
        TestData {
            rules: "partial",
            model: Some("m1"),
            layout: Some("l1,l2"),
            variant: None,
            options: Some("opt:a!1"),
            keycodes: Some("m1+m1-ter"),
            compat: Some("complete"),
            types: Some("complete"),
            symbols: Some("m1+l1:1+l2:2+extra:2+a:1+extra-bis:2+a-bis:1"),
            explicit_layouts: 2,
            ..TestData::default()
        },
    ];
    run(&ctx, "test_partial_rules (2 include paths)", &tests_2);
}
