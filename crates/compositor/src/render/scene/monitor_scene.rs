// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.
//
// The render stage event's context reference is the flag `context: true` (the renderer's context is live for this emission; docs/PICTURE.md, render-core's event bus change).

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::Object;

use crate::desktop::desktop_types::MonitorWp;
use crate::event::event_bus::{RenderStageEvent, bus};
use crate::helpers::time::time::SteadyTp;
use crate::render::context::RenderContext;
use crate::render::renderer::G_RENDERER;
use crate::render::scene::scene::IScene;
use crate::shared_defs::RenderStage;

/// The monitor scene.
pub struct MonitorScene {
    monitor: MonitorWp,
}

impl MonitorScene {
    /// Creates a new instance.
    pub fn new(monitor: MonitorWp) -> MonitorScene {
        MonitorScene { monitor }
    }
}

impl Object for MonitorScene {}
hyperwm_utils::impl_castable!(MonitorScene: dyn IScene);

impl IScene for MonitorScene {
    fn draw(&self, ctx: &RenderContext, now: &SteadyTp) {
        let monitor = self.monitor.lock();
        if !monitor.valid() {
            return;
        }

        let renderer = G_RENDERER.pin();

        if monitor.is_mirror() {
            renderer.blend(false);
            renderer.render_mirrored(ctx);
            renderer.blend(true);
            bus().events.render.stage.emit(RenderStageEvent {
                stage: RenderStage::PostMirror,
                monitor: monitor.clone(),
                context: true,
            });
            return;
        }

        let transformed_size = monitor.transformed_size.get();
        let geometry = CBox::new(
            0.0,
            0.0,
            (transformed_size.x as i32) as f64,
            (transformed_size.y as i32) as f64,
        );

        // HyperWM: a kiosk output draws its own program on black, and only black while the session is locked (docs/KIOSK.md sections 3 and 5)
        if crate::kiosk::kiosk_manager::is_kiosk_output(&monitor) {
            crate::kiosk::render::draw_kiosk_monitor(&renderer, ctx, &monitor, now, &geometry);
            return;
        }

        renderer.render_workspace(
            ctx,
            &monitor,
            &monitor.active_workspace.get(),
            now,
            &geometry,
        );
        renderer.render_lockscreen(ctx, &monitor, now, &geometry);

        // Render IME above the lockscreen so it can be used to unlock the session.
        renderer.render_ime(ctx, &monitor, now, &geometry);
    }
}
