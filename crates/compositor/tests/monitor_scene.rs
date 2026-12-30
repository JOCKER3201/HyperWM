// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_compositor::desktop::desktop_types::MonitorWp;
use hyperwm_compositor::helpers::time::time::SteadyTp;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::scene::monitor_scene::MonitorScene;
use hyperwm_compositor::render::scene::scene::IScene;

#[test]
fn monitor_scene_null_monitor_draw_is_no_op_through_scene_interface() {
    let monitor_scene = MonitorScene::new(MonitorWp::null());
    let scene: &dyn IScene = &monitor_scene;

    // No compositor or renderer is initialized in this test.
    let ctx = RenderContext::new();
    scene.draw(&ctx, &SteadyTp::default());
}
