// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit capture; docs/PICTURE.md section 7.
//
// Test names are `capture_privacy_<name>`.
// An isolated scene is `SceneResources::new_isolated(Sp::null(), None)` and a monitor scene is `SceneResources::new_monitor(Wp::null())`.

use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::scene_resources::SceneResources;
use hyperwm_utils::memory::{Sp, Wp, make_shared};

#[test]
fn capture_privacy_only_explicit_capture_sessions_filter_private_content() {
    for isolated in [false, true] {
        let ctx = RenderContext::new();
        let resources = if isolated {
            make_shared(SceneResources::new_isolated(Sp::null(), None))
        } else {
            make_shared(SceneResources::new_monitor(Wp::null()))
        };
        assert!(ctx.begin(resources));
        assert_eq!(ctx.read_only_effects(), isolated);
        assert!(!ctx.rendering_capture.get());

        for capture in [false, true] {
            for snapshot in [false, true] {
                for feedback_blocked in [false, true] {
                    ctx.rendering_capture.set(capture);
                    ctx.rendering_snapshot.set(snapshot);
                    ctx.block_surface_feedback.set(feedback_blocked);
                    assert!(
                        ctx.should_render_content(false),
                        "isolated {isolated}, capture {capture}, snapshot {snapshot}, feedback blocked {feedback_blocked}"
                    );
                    assert_eq!(
                        ctx.should_render_content(true),
                        !capture,
                        "isolated {isolated}, capture {capture}, snapshot {snapshot}, feedback blocked {feedback_blocked}"
                    );
                }
            }
        }
        ctx.reset();
    }
}

#[test]
fn capture_privacy_reset_and_reuse_do_not_inherit_capture_privacy() {
    let ctx = RenderContext::new();
    assert!(!ctx.rendering_capture.get());
    assert!(ctx.begin(Sp::null()));
    ctx.rendering_capture.set(true);
    assert!(!ctx.should_render_content(true));
    ctx.reset();
    assert!(!ctx.rendering_capture.get());
    assert!(ctx.should_render_content(true));
    assert!(ctx.begin(Sp::null()));
    assert!(!ctx.rendering_capture.get());
    assert!(ctx.should_render_content(true));
}
