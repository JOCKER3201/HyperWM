// Tests of crates/config/src/values/hyperwm_values.rs: the touch gesture
// options and HyperWM's own options. The expected names, types, defaults,
// ranges and descriptions of the touch gesture options are those documented
// in docs/DESKTOP.md (section 5); the desktop options' come from the same
// section and HyperDE's session script, whose settings they take over
// (tablet_mode auto/on/off, auto_rotate tablet/always/off, rotate_output, the
// rotation switch, ten desks per monitor), with defaults that keep standalone
// HyperWM plain.

use hyperwm_config::schema;
use hyperwm_config::values::config_values::{
    BoolValue, IValue, IntValue, StringValue, config_values,
};
use hyperwm_config::values::hyperwm_values::{
    all_config_values, extra_origin, hyperwm_config_values,
};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};

fn find(name: &str) -> Sp<dyn IValue> {
    hyperwm_config_values()
        .into_iter()
        .find(|v| v.name() == name)
        .unwrap_or_else(|| panic!("{name} missing"))
}

fn int(name: &str) -> (i64, Option<i64>, Option<i64>) {
    let v = find(name);
    let i = dynamic_pointer_cast::<IntValue, _>(&v);
    let i = i.try_deref().expect("an int option");
    (i.default_val(), i.min, i.max)
}

fn boolean(name: &str) -> bool {
    let v = find(name);
    let b = dynamic_pointer_cast::<BoolValue, _>(&v);
    b.try_deref().expect("a bool option").default_val()
}

#[test]
fn long_press_options() {
    assert!(!boolean("input:touchdevice:long_press_right_click"));
    assert_eq!(
        find("input:touchdevice:long_press_right_click").description(),
        "A single finger held still on a touch device right-clicks where it rests."
    );
    assert_eq!(
        int("input:touchdevice:long_press_time"),
        (500, Some(100), Some(5000))
    );
    assert_eq!(
        find("input:touchdevice:long_press_time").description(),
        "How long, in ms, the finger has to rest for long_press_right_click."
    );
}

#[test]
fn native_selection_option() {
    assert!(boolean("input:touchdevice:long_press_native_selection"));
    assert_eq!(
        find("input:touchdevice:long_press_native_selection").description(),
        "long_press_right_click leaves a resting finger to programs built on Chromium or Gecko, which select the word under it or open their own menu."
    );
}

#[test]
fn bottom_swipe_options() {
    assert!(!boolean("gestures:bottom_swipe_touch"));
    assert_eq!(
        int("gestures:bottom_swipe_touch_zone"),
        (32, Some(1), Some(500))
    );
    assert_eq!(
        int("gestures:bottom_swipe_touch_fast_zone"),
        (0, Some(0), Some(1000))
    );
    assert_eq!(
        int("gestures:bottom_swipe_touch_fast_time"),
        (30, Some(1), Some(500))
    );
    assert_eq!(
        find("gestures:bottom_swipe_touch").description(),
        "take a swipe from the bottom edge of a touchscreen from the client and report it as the bottomswipe IPC event"
    );
}

#[test]
fn desktop_options_keep_standalone_hyperwm() {
    // tablet mode follows the switch (a state only); no rotation, no
    // workspaces per monitor unless set (HyperDE ships its own defaults).
    assert_eq!(int("desktop:tablet_mode"), (0, Some(0), Some(2)));
    assert_eq!(int("desktop:auto_rotate"), (0, Some(0), Some(2)));
    assert_eq!(
        int("desktop:workspaces_per_monitor"),
        (0, Some(0), Some(100))
    );
    assert!(!boolean("desktop:rotation_lock"));
    // HyperWM's own overview is on unless turned off (docs/OVERVIEW.md).
    assert!(boolean("desktop:overview"));
    let v = find("desktop:rotate_output");
    let s = dynamic_pointer_cast::<StringValue, _>(&v);
    assert_eq!(s.try_deref().expect("a string option").default_val(), "");
}

#[test]
fn every_extra_has_an_origin_and_is_no_general_option() {
    let general: Vec<String> = config_values()
        .iter()
        .map(|v| v.name().to_string())
        .collect();
    let extras = hyperwm_config_values();
    assert_eq!(extras.len(), 14);
    for v in &extras {
        let origin = extra_origin(v.name()).expect("an origin");
        assert!(
            !general.iter().any(|n| n == v.name()),
            "{} is in the general table",
            v.name()
        );
        if v.name().starts_with("desktop:") {
            assert!(!origin.source.is_empty());
        } else {
            assert_eq!(origin.source, "docs/DESKTOP.md section 5");
        }
    }
    assert_eq!(all_config_values().len(), general.len() + extras.len());
}

#[test]
fn extras_in_the_schema() {
    schema::option_key_of("gestures:bottom_swipe_touch_fast_zone").expect("key");
    let key = schema::option_key_of("desktop:tablet_mode").expect("key");
    assert_eq!(key.kind, schema::ValueKind::Enum);
    assert_eq!(key.default, "'auto'");
    assert_eq!(key.description[0].0, "Type");
    assert!(key.description.iter().any(|(k, _)| k == "Origin"));
}

#[test]
fn the_overview_option_describes_the_redesigned_overview() {
    // The overview's desks are rows and a desk's windows a row of covers over
    // the wallpaper (docs/OVERVIEW.md section 13.1), not tiles.
    assert_eq!(
        find("desktop:overview").description(),
        "the window overview (desks as rows over the wallpaper, a desk's live windows as a row of covers, docs/OVERVIEW.md); off: the overview dispatcher does nothing and bottom-edge swipes are posted as the bottomswipe IPC events"
    );
}
