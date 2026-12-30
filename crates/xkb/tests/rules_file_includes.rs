// Ported from libxkbcommon 1.13.2 (MIT):
//   test/rules-file-includes.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: only the private API (`xkb_components_from_rules_names`) is exercised, as in
// PORT: rules_file.rs. XKB_CONFIG_ROOT is the test data directory, so `%S` expands to it.

use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::utils::{streq_not_null, streq_null};
use hyperwm_xkb::xkbcomp::rules::{ComponentNames, xkb_components_from_rules_names};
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

    /// Or set this if `xkb_components_from_rules_names()` should fail.
    should_fail: bool,
}

fn test_rules(ctx: &Rc<Context>, data: &TestData<'_>) -> bool {
    let rmlvo = RuleNames {
        rules: Some(data.rules.to_owned()),
        model: data.model.map(str::to_owned),
        layout: data.layout.map(str::to_owned),
        variant: data.variant.map(str::to_owned),
        options: data.options.map(str::to_owned),
    };
    let mut kccgst = ComponentNames::default();
    if !xkb_components_from_rules_names(ctx, &rmlvo, &mut kccgst, None) {
        eprintln!("Received : FAILURE");
        return data.should_fail;
    }
    eprintln!("Received : {kccgst:?}");

    streq_not_null(kccgst.keycodes.as_deref(), data.keycodes)
        && streq_not_null(kccgst.types.as_deref(), data.types)
        && streq_not_null(kccgst.compatibility.as_deref(), data.compat)
        && streq_not_null(kccgst.symbols.as_deref(), data.symbols)
        && streq_null(kccgst.geometry.as_deref(), data.geometry)
}

#[test]
fn rules_file_includes() {
    let mut root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    root.push("tests");
    root.push("data");
    let root = root.to_string_lossy().into_owned();
    // SAFETY: this integration test binary has a single test, so nothing else touches the
    // environment concurrently.
    unsafe { std::env::set_var("XKB_CONFIG_ROOT", &root) };

    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    assert!(xkb_context_include_path_append(&ctx, &root) != 0);

    let simple = TestData {
        model: Some("my_model"),
        layout: Some("my_layout"),
        variant: Some(""),
        options: Some(""),
        keycodes: Some("my_keycodes"),
        types: Some("default_types"),
        compat: Some("default_compat"),
        symbols: Some("my_symbols"),
        ..TestData::default()
    };

    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-simple",
            ..simple_copy(&simple)
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-nested",
            ..simple_copy(&simple)
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-looped",
            should_fail: true,
            ..simple_copy(&simple)
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-before-after",
            model: Some("before_model"),
            symbols: Some("default_symbols"),
            ..simple_copy(&simple)
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-options",
            variant: Some("my_variant"),
            options: Some("option11,my_option,colon:opt,option111"),
            compat: Some("default_compat+substring+group(bla)|some:compat"),
            symbols: Some("my_symbols+extra_variant+altwin(menu)"),
            ..simple_copy(&simple)
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-loop-twice",
            ..simple_copy(&simple)
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-no-newline",
            should_fail: true,
            ..TestData::default()
        }
    ));
    assert!(test_rules(
        &ctx,
        &TestData {
            rules: "inc-src-relative-path",
            ..simple_copy(&simple)
        }
    ));
}

fn simple_copy<'a>(d: &TestData<'a>) -> TestData<'a> {
    TestData {
        rules: d.rules,
        model: d.model,
        layout: d.layout,
        variant: d.variant,
        options: d.options,
        keycodes: d.keycodes,
        types: d.types,
        compat: d.compat,
        symbols: d.symbols,
        geometry: d.geometry,
        should_fail: d.should_fail,
    }
}
