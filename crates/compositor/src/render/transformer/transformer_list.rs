// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// The entries are `Sp<dyn IWindowTransformer>` so that `get<T>()` hands out a typed pointer (`dynamic_pointer_cast`); `emplace<T>` returns the typed `Sp<T>` the same way.
// The loops walk a snapshot of the list, so that a transformer that reaches back into the list while it runs (a timer callback, a damage call) cannot invalidate the walk.

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Castable, Mut, Object, Sp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::upcast;

use crate::render::context::RenderContext;
use crate::render::pass::surface_pass_element::SurfaceRenderData;
use crate::render::pass::tex_pass_element::MotionBlurData;
use crate::render::transformer::transformer::{
    IWindowTransformer, WindowTransformBuffer, WindowTransformContext, WindowTransformPlan,
    WindowTransformStage,
};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The window transformer list.
#[derive(Default)]
pub struct WindowTransformerList {
    /// The transformers.
    transformers: Mut<Vec<Sp<dyn IWindowTransformer>>>,
}

impl Object for WindowTransformerList {}
hyperwm_utils::impl_castable!(WindowTransformerList);

impl WindowTransformerList {
    /// `emplace<T>(args...)`: the transformer is constructed by the caller.
    pub fn emplace<T: IWindowTransformer + Castable + Object + 'static>(
        &self,
        transformer: T,
    ) -> Sp<T> {
        let transformer = make_shared(transformer);
        self.transformers
            .push(upcast!(transformer.clone(), dyn IWindowTransformer));
        self.sort();
        transformer
    }

    /// `get<T>()`: the first transformer of type `T`, null when there is
    /// none.
    pub fn get<T: Castable + Object + 'static>(&self) -> Sp<T> {
        for transformer in self.transformers.snapshot() {
            let typed = dynamic_pointer_cast::<T, _>(&transformer);
            if typed.valid() {
                return typed;
            }
        }

        Sp::null()
    }

    /// No transformer is active.
    pub fn empty(&self) -> bool {
        !self.transformers.any(|t| t.active())
    }

    pub fn blocks_direct_scanout(&self) -> bool {
        self.transformers.any(|t| t.blocks_direct_scanout())
    }

    pub fn transformed_extents(&self, current_box: &CBox) -> CBox {
        let mut box_ = *current_box;
        for transformer in self.transformers.snapshot() {
            if !transformer.active() {
                continue;
            }

            box_ = transformer.transformed_extents(&box_);
        }

        box_
    }

    /// The stages of the active transformers (the full boxes forward, the required boxes backward)
    /// and the part of the window the first stage needs.
    pub fn plan(&self, current_box: &CBox, output_box: &CBox) -> WindowTransformPlan {
        let transformers = self.transformers.snapshot();
        let mut plan = WindowTransformPlan {
            output_box: *output_box,
            ..Default::default()
        };

        let mut full_box = *current_box;
        for transformer in &transformers {
            if !transformer.active() {
                continue;
            }

            let full_output_box = transformer.transformed_extents(&full_box);
            plan.stages.push(WindowTransformStage {
                full_input_box: full_box,
                full_output_box,
                allocates_output_buffer: transformer.allocates_output_buffer(),
                ..Default::default()
            });
            full_box = full_output_box;
        }

        let mut required_box = output_box.intersection(&full_box);
        let mut stage_index = plan.stages.len();
        for transformer in transformers.iter().rev() {
            if !transformer.active() {
                continue;
            }

            stage_index -= 1;
            let stage = &mut plan.stages[stage_index];
            stage.output_box = required_box.intersection(&stage.full_output_box);
            required_box = transformer
                .source_box_for_output(&stage.output_box, &stage.full_input_box)
                .intersection(&stage.full_input_box);
            stage.input_box = required_box;
        }

        plan.source_box = required_box;
        plan
    }

    pub fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        let mut box_ = *current_box;
        for transformer in self.transformers.snapshot() {
            if !transformer.active() {
                continue;
            }

            box_ = transformer.transform_box_for_damage(&box_);
        }

        box_
    }

    pub fn pre_window_render(&self, ctx: &RenderContext, render_data: &mut SurfaceRenderData) {
        for transformer in self.transformers.snapshot() {
            if transformer.active() {
                transformer.pre_window_render(ctx, render_data);
            }
        }
    }

    pub fn amend_transformed_render_data(
        &self,
        ctx: &RenderContext,
        current_box: &CBox,
        mut motion_blur_data: Option<&mut MotionBlurData>,
        presentation: &WindowRenderPresentation,
    ) {
        for transformer in self.transformers.snapshot() {
            if transformer.active() {
                transformer.amend_transformed_render_data(
                    ctx,
                    current_box,
                    motion_blur_data.as_deref_mut(),
                    presentation,
                );
            }
        }
    }

    /// Runs the active transformers in order, each on the output of the one before, with the boxes
    /// of its stage; stops at the first that fails.
    pub fn transform(
        &self,
        ctx: &RenderContext,
        input: &WindowTransformBuffer,
        plan: &WindowTransformPlan,
        context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        let mut last = input.clone();
        let mut stage = 0;
        for transformer in self.transformers.snapshot() {
            if !transformer.active() {
                continue;
            }

            if stage >= plan.stages.len() {
                break;
            }

            let mut stage_context = context.clone();
            stage_context.current_box = plan.stages[stage].full_input_box;
            stage_context.input_box = plan.stages[stage].input_box;
            stage_context.output_box = plan.stages[stage].output_box;
            last = transformer.transform(ctx, &last, &stage_context);
            if !last.success {
                break;
            }

            stage += 1;
        }

        last
    }

    pub fn remove_inactive(&self) {
        self.transformers.erase_if(|t| !t.active());
    }

    /// Stable, by ascending priority.
    fn sort(&self) {
        let mut transformers = self.transformers.take();
        hyperwm_utils::misc::sort_by_less(&mut transformers, |a, b| a.priority() < b.priority());
        self.transformers.set(transformers);
    }
}
