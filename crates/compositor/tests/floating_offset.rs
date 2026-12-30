// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.

use hyperwm_compositor::desktop::view::window::floating_offset::{
    FloatingOffset, FloatingOffsetSource,
};
use hyperwm_utils::math::Vector2D;

#[test]
fn floating_offset_defaults_to_no_window_displacement() {
    let offset = FloatingOffset::default();
    assert_eq!(offset.value(), Vector2D::default());
    assert_eq!(offset.source(), FloatingOffsetSource::Window);
}

#[test]
fn floating_offset_last_writer_replaces_value_and_source() {
    let mut offset = FloatingOffset::default();
    offset.set(Vector2D::new(7.0, 11.0), FloatingOffsetSource::Window);
    assert_eq!(offset.value(), Vector2D::new(7.0, 11.0));
    assert_eq!(offset.source(), FloatingOffsetSource::Window);

    offset.set(Vector2D::new(23.0, 37.0), FloatingOffsetSource::Workspace);
    assert_eq!(offset.value(), Vector2D::new(23.0, 37.0));
    assert_eq!(offset.source(), FloatingOffsetSource::Workspace);

    offset.set(Vector2D::new(3.0, 5.0), FloatingOffsetSource::Window);
    assert_eq!(offset.value(), Vector2D::new(3.0, 5.0));
    assert_eq!(offset.source(), FloatingOffsetSource::Window);
}

#[test]
fn floating_offset_clear_drops_workspace_provenance() {
    let mut offset = FloatingOffset::default();
    offset.set(Vector2D::new(23.0, 37.0), FloatingOffsetSource::Workspace);
    offset.clear();
    assert_eq!(offset.value(), Vector2D::default());
    assert_eq!(offset.source(), FloatingOffsetSource::Window);
}
