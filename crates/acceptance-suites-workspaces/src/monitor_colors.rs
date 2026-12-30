// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Colour management fields of the monitor list.

use std::time::Duration;

use hyperwm_acceptance::{InstanceOptions, Json, Suite, Test, TestCase, TestResult};

use crate::util::*;

/// The suite with the colour management test.
pub fn suite() -> Suite {
    Suite {
        name: "monitor_colors",
        options: InstanceOptions::default,
        tests: vec![TestCase::new(
            "monitors_color_management",
            monitors_color_management,
        )],
    }
}

/// The entry of `name` in the `j/monitors` reply.
fn monitor_entry(t: &Test, name: &str) -> Option<Json> {
    let reply = t.request_json("monitors");
    reply
        .as_array()?
        .iter()
        .find(|m| m.get("name").and_then(Json::as_str) == Some(name))
        .cloned()
}

/// Waits until the colour fields of `HEADLESS-2` show the given preset (and
/// SDR brightness and saturation when given).
fn wait_color_fields(t: &Test, preset: &str, sdr: Option<(f64, f64)>) -> bool {
    t.wait_for(Duration::from_secs(5), || {
        let Some(m) = monitor_entry(t, "HEADLESS-2") else {
            return false;
        };
        let near = |key: &str, want: f64| {
            m.get(key)
                .and_then(Json::as_f64)
                .is_some_and(|v| (v - want).abs() < 1e-6)
        };
        m.get("colorManagementPreset").and_then(Json::as_str) == Some(preset)
            && sdr.is_none_or(|(b, s)| near("sdrBrightness", b) && near("sdrSaturation", s))
    })
}

fn monitors_color_management(t: &mut Test) -> TestResult {
    let monitors = t.request("j/monitors");
    hyperwm_acceptance::require_contains!(t, &monitors, "\"colorManagementPreset\": ");

    monitor_rule(
        t,
        &[("output", "HEADLESS-2"), ("bitdepth", "10"), ("cm", "wide")],
    )?;
    // monitor settings are applied after a frame is pushed
    pause(500);

    let monitors = t.request("j/monitors");
    hyperwm_acceptance::require_contains!(t, &monitors, "\"colorManagementPreset\": ");
    // the applied value, not only the field's presence
    let applied = wait_color_fields(t, "wide", None);
    a_true!(t, applied, "the preset did not become wide");

    monitor_rule(
        t,
        &[
            ("output", "HEADLESS-2"),
            ("bitdepth", "10"),
            ("cm", "srgb"),
            ("sdrbrightness", "1.2"),
            ("sdrsaturation", "0.98"),
        ],
    )?;
    pause(500);

    let monitors = t.request("j/monitors");
    hyperwm_acceptance::require_contains!(t, &monitors, "\"colorManagementPreset\": ");
    hyperwm_acceptance::require_contains!(t, &monitors, "\"sdrBrightness\": ");
    hyperwm_acceptance::require_contains!(t, &monitors, "\"sdrSaturation\": ");
    let applied = wait_color_fields(t, "srgb", Some((1.2, 0.98)));
    a_true!(
        t,
        applied,
        "the preset, brightness and saturation did not change"
    );
    Ok(())
}
