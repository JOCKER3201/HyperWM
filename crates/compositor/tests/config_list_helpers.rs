// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the configuration helpers behind the dispatcher
// grammar: the required-field errors of a list entry's field and which
// deprecation notices the manager reports, plus the direction and toggle
// aliases of the dispatcher grammar.

use hypertk_gvariant::Variant;
use hyperwm_compositor::config::config_manager::{IConfigManager, set_mgr};
use hyperwm_compositor::config::lists::{ListEntry, parse_table_field};
use hyperwm_compositor::config::manager::LuaConfigManager;
use hyperwm_compositor::config::typed_values::{ConfigInt, IConfigValue, ParseErrorCode};
use hyperwm_config::dispatchers::{Direction, ToggleAction, parse_direction_str, parse_toggle_str};
use hyperwm_utils::memory::{Up, make_unique};
use hyperwm_utils::upcast;

// The direction and toggle aliases of the dispatcher grammar; there is no
// default direction (an unknown name is `None`).
#[test]
fn config_list_helpers_parse_direction_aliases() {
    assert_eq!(parse_direction_str("left"), Some(Direction::Left));
    assert_eq!(parse_direction_str("l"), Some(Direction::Left));
    assert_eq!(parse_direction_str("right"), Some(Direction::Right));
    assert_eq!(parse_direction_str("r"), Some(Direction::Right));
    assert_eq!(parse_direction_str("up"), Some(Direction::Up));
    assert_eq!(parse_direction_str("t"), Some(Direction::Up));
    assert_eq!(parse_direction_str("down"), Some(Direction::Down));
    assert_eq!(parse_direction_str("b"), Some(Direction::Down));
    assert_eq!(parse_direction_str("???"), None);
}

#[test]
fn config_list_helpers_parse_toggle_aliases() {
    assert_eq!(parse_toggle_str(""), ToggleAction::Toggle);
    assert_eq!(parse_toggle_str("toggle"), ToggleAction::Toggle);
    assert_eq!(parse_toggle_str("enable"), ToggleAction::Enable);
    assert_eq!(parse_toggle_str("on"), ToggleAction::Enable);
    assert_eq!(parse_toggle_str("disable"), ToggleAction::Disable);
    assert_eq!(parse_toggle_str("off"), ToggleAction::Disable);
}

#[test]
fn config_list_helpers_parse_table_field_missing_field_and_prefixed_errors() {
    let parser = ConfigInt::with_default(0);

    let empty = ListEntry {
        source_info: "test[0]".into(),
        fields: vec![],
    };
    let err = parse_table_field(&empty, "required", &parser);
    assert_eq!(err.error_code, ParseErrorCode::BadValue);
    assert!(err.message.contains("missing required field"));

    let with_count = ListEntry {
        source_info: "test[1]".into(),
        fields: vec![(
            "count".into(),
            Variant::Variant(Box::new(Variant::String("bad".into()))),
        )],
    };
    let err = parse_table_field(&with_count, "count", &parser);
    assert_eq!(err.error_code, ParseErrorCode::BadType);
    assert!(err.message.contains("field \"count\":"));
}

#[test]
fn config_list_helpers_deprecation_notices_only_include_used_deprecated_values() {
    let manager = LuaConfigManager::create();
    set_mgr(upcast!(manager, dyn IConfigManager));
    let m = LuaConfigManager::current().unwrap();

    // The two values (one ordinary, one deprecated) go into the manager's map of values.
    let ordinary: Up<dyn IConfigValue> =
        upcast!(make_unique(ConfigInt::with_default(0)), dyn IConfigValue);
    let deprecated: Up<dyn IConfigValue> =
        upcast!(make_unique(ConfigInt::with_default(0)), dyn IConfigValue);
    deprecated.set_deprecated("use replacement");
    m.insert_value("test.ordinary", ordinary);
    m.insert_value("test.deprecated", deprecated);

    assert!(m.deprecation_notices().is_empty());

    assert!(
        m.with_option("test.ordinary", |v| v.parse(&Variant::Int64(1)).is_ok())
            .unwrap()
    );
    assert!(m.deprecation_notices().is_empty());

    assert!(
        m.with_option("test.deprecated", |v| v.parse(&Variant::Int64(1)).is_ok())
            .unwrap()
    );

    let notices = m.deprecation_notices();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0], "test.deprecated: use replacement");
    drop(m);
    set_mgr(Up::null());
}
