// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_compositor::desktop::view::window::window_backend::WindowConfigureAckTracker;
use hyperwm_utils::math::Vector2D;

#[test]
fn window_backend_configure_ack_selects_latest_matching_serial() {
    let mut tracker = WindowConfigureAckTracker::default();
    tracker.add(10, Vector2D::new(100.0, 100.0));
    tracker.add(20, Vector2D::new(200.0, 200.0));
    tracker.add(30, Vector2D::new(300.0, 300.0));

    assert_eq!(tracker.acknowledge(25), Some(Vector2D::new(200.0, 200.0)));
    assert_eq!(tracker.acknowledge(30), Some(Vector2D::new(300.0, 300.0)));
    assert!(tracker.empty());
}

#[test]
fn window_backend_configure_ack_ignores_older_serial() {
    let mut tracker = WindowConfigureAckTracker::default();
    tracker.add(20, Vector2D::new(200.0, 200.0));

    assert_eq!(tracker.acknowledge(19), None);
    assert!(!tracker.empty());
}

#[test]
fn window_backend_configure_ack_drops_superseded_entries() {
    let mut tracker = WindowConfigureAckTracker::default();
    tracker.add(10, Vector2D::new(100.0, 100.0));
    tracker.add(20, Vector2D::new(200.0, 200.0));

    assert_eq!(tracker.acknowledge(20), Some(Vector2D::new(200.0, 200.0)));
    assert!(tracker.empty());
}
