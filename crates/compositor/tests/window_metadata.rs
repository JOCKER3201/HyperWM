// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_compositor::desktop::view::window::window_metadata::WindowMetadata;

#[test]
fn window_metadata_first_map_preserves_current_app_id() {
    let metadata = WindowMetadata::new();

    assert!(metadata.update_title("pre-map title"));
    assert!(metadata.update_app_id("pre-map app"));

    metadata.initialize_on_first_map("mapped title", "mapped app");

    assert_eq!(metadata.title(), "mapped title");
    assert_eq!(metadata.app_id(), "pre-map app");
    assert_eq!(metadata.initial_title(), "mapped title");
    assert_eq!(metadata.initial_app_id(), "mapped app");
}

#[test]
fn window_metadata_updates_report_changes() {
    let metadata = WindowMetadata::new();

    assert!(!metadata.update_title(""));
    assert!(metadata.update_title("title"));
    assert!(!metadata.update_title("title"));
    assert_eq!(metadata.title(), "title");

    assert!(!metadata.update_app_id(""));
    assert!(metadata.update_app_id("app"));
    assert!(!metadata.update_app_id("app"));
    assert_eq!(metadata.app_id(), "app");
}

#[test]
fn window_metadata_stable_ids_are_unique_and_sequential() {
    let first = WindowMetadata::new();
    let second = WindowMetadata::new();

    assert_eq!(second.stable_id(), first.stable_id() + 1);
}
