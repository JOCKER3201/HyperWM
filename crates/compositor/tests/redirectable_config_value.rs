// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The fixture installs a configuration manager that is never loaded (it reads
// no file) and puts the test's values into its map. The values are
// parsed from GVariant values. The lookup counter of `get_config_value` is a
// counting population hook around the manager's.

use std::cell::Cell;
use std::rc::Rc;

use hypertk_gvariant::Variant;
use hyperwm_compositor::config::config_manager::{IConfigManager, mgr, set_mgr};
use hyperwm_compositor::config::config_value::{
    ConfigValue, flush_caches, local_config_value_populate, set_populate_hook,
};
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::redirectable_config_value::RedirectableConfigValue;
use hyperwm_compositor::config::typed_values::{
    ConfigBool, ConfigInt, ConfigString, IConfigValue, ParseErrorCode,
};
use hyperwm_utils::memory::{Object, Up, make_unique};
use hyperwm_utils::upcast;

const TARGET: &str = "test.redirect.target_value";
const FALLBACK: &str = "test.redirect.fallback_value";

fn boxed<T: IConfigValue + Object + 'static>(v: T) -> Up<dyn IConfigValue> {
    upcast!(make_unique(v), dyn IConfigValue)
}

struct Fixture {
    lookups: Rc<Cell<usize>>,
}

fn setup() -> Fixture {
    let manager = LuaConfigManager::create();
    set_mgr(upcast!(manager, dyn IConfigManager));

    let lookups = Rc::new(Cell::new(0));
    let l = lookups.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| {
        l.set(l.get() + 1);
        local_config_value_populate(name)
    })));
    flush_caches();

    let m = LuaConfigManager::current().unwrap();
    m.insert_value(TARGET, boxed(ConfigInt::ranged(10, 0, 100)));
    m.insert_value(FALLBACK, boxed(ConfigInt::ranged(20, 0, 100)));

    Fixture { lookups }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        set_mgr(Up::null());
    }
}

fn manager() -> hyperwm_utils::memory::Pinned<LuaConfigManager> {
    LuaConfigManager::current().unwrap()
}

fn parse_top(name: &str, v: Variant) -> ParseErrorCode {
    manager()
        .with_option(name, |val| val.parse(&v).error_code)
        .unwrap()
}

fn parse_int(name: &str, value: i64) -> ParseErrorCode {
    parse_top(name, Variant::Int64(value))
}

fn reset(name: &str) {
    manager().with_option(name, |v| {
        IConfigValue::reset(v);
        v.reset_set_by_user();
    });
}

#[test]
fn redirectable_config_value_test_selects_by_explicitness_without_looking_up_on_read() {
    let f = setup();
    let value = RedirectableConfigValue::<i64>::new(TARGET, FALLBACK, None);
    let target = ConfigValue::<i64>::new(TARGET);
    let lookups = f.lookups.get();
    assert!(value.good());

    for target_set in [false, true] {
        for fallback_set in [false, true] {
            reset(TARGET);
            reset(FALLBACK);
            if fallback_set {
                assert_eq!(parse_int(FALLBACK, 47), ParseErrorCode::Ok);
            }
            if target_set {
                assert_eq!(parse_int(TARGET, 31), ParseErrorCode::Ok);
            }

            let expected = if target_set {
                31
            } else if fallback_set {
                47
            } else {
                20
            };
            assert_eq!(
                value.get(),
                expected,
                "target set: {target_set}, fallback set: {fallback_set}"
            );
            assert_eq!(target.set_by_user(), target_set);
        }
    }

    assert_eq!(f.lookups.get(), lookups);
}

#[test]
fn redirectable_config_value_test_explicit_default_and_zero_override_fallback() {
    let _f = setup();
    let value = RedirectableConfigValue::<i64>::new(TARGET, FALLBACK, None);
    assert_eq!(parse_int(FALLBACK, 47), ParseErrorCode::Ok);

    for explicit_value in [10, 0] {
        assert_eq!(parse_int(TARGET, explicit_value), ParseErrorCode::Ok);
        assert_eq!(value.get(), explicit_value);
    }
}

#[test]
fn redirectable_config_value_test_explicit_false_overrides_fallback_including_integer_compatibility()
 {
    let _f = setup();
    manager().insert_value(TARGET, boxed(ConfigBool::new(false)));
    manager().insert_value(FALLBACK, boxed(ConfigBool::new(true)));

    let boolean = RedirectableConfigValue::<bool>::new(TARGET, FALLBACK, None);
    let integer = RedirectableConfigValue::<i64>::new(TARGET, FALLBACK, None);
    assert!(boolean.get());
    assert_eq!(integer.get(), 1);

    assert_eq!(
        parse_top(TARGET, Variant::Boolean(false)),
        ParseErrorCode::Ok
    );
    assert!(!boolean.get());
    assert_eq!(integer.get(), 0);
}

#[test]
fn redirectable_config_value_test_explicit_empty_string_overrides_fallback() {
    let _f = setup();
    manager().insert_value(TARGET, boxed(ConfigString::with_default("")));
    manager().insert_value(FALLBACK, boxed(ConfigString::with_default("legacy")));

    let value = RedirectableConfigValue::<String>::new(TARGET, FALLBACK, None);
    assert_eq!(value.get(), "legacy");

    assert_eq!(
        parse_top(TARGET, Variant::String(String::new())),
        ParseErrorCode::Ok
    );
    assert_eq!(value.get(), "");
}

#[test]
fn redirectable_config_value_test_transforms_only_fallback_and_reads_current_values() {
    let _f = setup();
    let calls = Rc::new(Cell::new(0usize));
    let c = calls.clone();
    let value = RedirectableConfigValue::<i64>::new(
        TARGET,
        FALLBACK,
        Some(Rc::new(move |fallback: i64| {
            c.set(c.get() + 1);
            2 * fallback + 1
        })),
    );

    assert_eq!(value.get(), 41);
    assert_eq!(calls.get(), 1);
    assert_eq!(parse_int(FALLBACK, 7), ParseErrorCode::Ok);
    assert_eq!(value.get(), 15);
    assert_eq!(calls.get(), 2);

    assert_eq!(parse_int(TARGET, 0), ParseErrorCode::Ok);
    assert_eq!(value.get(), 0);
    assert_eq!(parse_int(FALLBACK, 8), ParseErrorCode::Ok);
    assert_eq!(value.get(), 0);
    assert_eq!(calls.get(), 2);

    manager().with_option(TARGET, |v| v.reset_set_by_user());
    assert_eq!(value.get(), 17);
    assert_eq!(calls.get(), 3);
    assert_eq!(value.get(), 17);
    assert_eq!(calls.get(), 4);
}

#[test]
fn redirectable_config_value_test_observes_value_and_explicitness_resets_separately() {
    let _f = setup();
    let value = RedirectableConfigValue::<i64>::new(TARGET, FALLBACK, None);
    let target = ConfigValue::<i64>::new(TARGET);
    assert_eq!(parse_int(FALLBACK, 47), ParseErrorCode::Ok);
    assert_eq!(parse_int(TARGET, 31), ParseErrorCode::Ok);
    assert_eq!(value.get(), 31);

    manager().with_option(TARGET, IConfigValue::reset);
    assert!(target.set_by_user());
    assert_eq!(value.get(), 10);

    manager().with_option(TARGET, |v| v.reset_set_by_user());
    assert!(!target.set_by_user());
    assert_eq!(value.get(), 47);

    reset(FALLBACK);
    assert_eq!(value.get(), 20);
}

#[test]
fn redirectable_config_value_test_rejected_parse_preserves_selection() {
    let _f = setup();
    let value = RedirectableConfigValue::<i64>::new(TARGET, FALLBACK, None);
    let target = ConfigValue::<i64>::new(TARGET);
    assert_eq!(parse_int(FALLBACK, 47), ParseErrorCode::Ok);

    assert_eq!(parse_int(TARGET, 101), ParseErrorCode::OutOfRange);
    assert!(!target.set_by_user());
    assert_eq!(value.get(), 47);

    assert_eq!(parse_int(TARGET, 31), ParseErrorCode::Ok);
    assert_eq!(parse_int(TARGET, 101), ParseErrorCode::OutOfRange);
    assert!(target.set_by_user());
    assert_eq!(value.get(), 31);
}

#[test]
fn redirectable_config_value_test_cache_flush_refreshes_data_and_explicitness_for_both_bindings() {
    let _f = setup();
    let value = RedirectableConfigValue::<i64>::new(TARGET, FALLBACK, None);
    let target = ConfigValue::<i64>::new(TARGET);
    assert_eq!(parse_int(TARGET, 31), ParseErrorCode::Ok);
    assert_eq!(parse_int(FALLBACK, 47), ParseErrorCode::Ok);
    assert_eq!(value.get(), 31);

    // the old slots stay alive in the old bindings until the flush
    manager().insert_value(TARGET, boxed(ConfigInt::with_default(8)));
    manager().insert_value(FALLBACK, boxed(ConfigInt::with_default(9)));
    flush_caches();

    assert!(!target.set_by_user());
    assert_eq!(value.get(), 9);
    assert_eq!(parse_int(TARGET, 17), ParseErrorCode::Ok);
    assert!(target.set_by_user());
    assert_eq!(value.get(), 17);

    reset(TARGET);
    assert_eq!(parse_int(FALLBACK, 25), ParseErrorCode::Ok);
    assert_eq!(value.get(), 25);
}

#[test]
fn redirectable_config_value_test_rebind_refreshes_explicitness_along_with_data() {
    let _f = setup();
    let value = ConfigValue::<i64>::new(TARGET);
    assert_eq!(parse_int(TARGET, 31), ParseErrorCode::Ok);
    assert!(value.set_by_user());

    value.bind(FALLBACK);
    assert!(!value.set_by_user());
    assert_eq!(value.get(), 20);
    assert_eq!(parse_int(FALLBACK, 47), ParseErrorCode::Ok);
    assert!(value.set_by_user());
    assert_eq!(value.get(), 47);
}

#[test]
fn redirectable_config_value_test_canonical_and_legacy_names_share_live_explicitness() {
    let _f = setup();
    let m = mgr().unwrap();
    let canonical = m.get_config_slot(TARGET).expect("canonical");
    let legacy = m
        .get_config_slot("test:redirect:target-value")
        .expect("legacy");
    drop(m);
    let value = ConfigValue::<i64>::new("test:redirect:target-value");
    assert!(Rc::ptr_eq(&canonical, &legacy));
    assert!(!canonical.set_by_user());
    assert!(!value.set_by_user());

    assert_eq!(parse_int(TARGET, 0), ParseErrorCode::Ok);
    assert!(canonical.set_by_user());
    assert!(legacy.set_by_user());
    assert!(value.set_by_user());
    assert_eq!(value.get(), 0);

    reset(TARGET);
    assert!(!canonical.set_by_user());
    assert!(!legacy.set_by_user());
    assert!(!value.set_by_user());
    assert_eq!(value.get(), 10);
}
