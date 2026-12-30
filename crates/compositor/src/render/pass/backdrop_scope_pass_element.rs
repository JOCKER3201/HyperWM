// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::{Mut, Object, Sp, Up};

use crate::rassert;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::renderer::G_RENDERER;

/// The backdrop scope.
pub struct BackdropScope {
    pub required: Mut<bool>,
    pub damage: Mut<Region>,
}

impl Default for BackdropScope {
    fn default() -> Self {
        BackdropScope {
            required: Mut::new(false),
            damage: Mut::new(Region::default()),
        }
    }
}

impl Object for BackdropScope {}

/// The backdrop scope planner.
#[derive(Default)]
pub struct BackdropScopePlanner {
    scopes: Vec<Sp<BackdropScope>>,
}

impl BackdropScopePlanner {
    pub fn begin(&mut self, scope: Sp<BackdropScope>) {
        rassert!(scope.valid(), "Cannot plan a null backdrop scope");
        scope.required.set(false);
        scope.damage.borrow_mut().clear();
        self.scopes.push(scope);
    }

    pub fn add_live_blur(&mut self, damage: &Region) {
        let Some(back) = self.scopes.last() else {
            return;
        };

        back.required.set(true);
        back.damage.borrow_mut().add(damage);
    }

    pub fn end(&mut self, scope: Sp<BackdropScope>, bounds: &CBox) {
        rassert!(
            self.scopes.last().is_some_and(|back| *back == scope),
            "Unbalanced backdrop scope markers"
        );
        if scope.required.get() {
            scope
                .damage
                .borrow_mut()
                .intersect(&Region::from_box(bounds));
        }
        self.scopes.pop();
    }

    pub fn empty(&self) -> bool {
        self.scopes.is_empty()
    }
}

/// The backdrop scope action.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BackdropScopeAction {
    #[default]
    Begin = 0,
    End,
}

/// The backdrop scope pass element.
pub struct BackdropScopePassElement {
    base: PassElementBase,
    action: BackdropScopeAction,
    scope: Sp<BackdropScope>,
}

impl BackdropScopePassElement {
    /// Creates a new instance.
    pub fn new(action: BackdropScopeAction, scope: Sp<BackdropScope>) -> BackdropScopePassElement {
        BackdropScopePassElement {
            base: PassElementBase::default(),
            action,
            scope,
        }
    }

    pub fn action(&self) -> BackdropScopeAction {
        self.action
    }

    pub fn scope(&self) -> Sp<BackdropScope> {
        self.scope.clone()
    }
}

hyperwm_utils::impl_castable!(BackdropScopePassElement: dyn IPassElement);
impl Object for BackdropScopePassElement {}

impl IPassElement for BackdropScopePassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn draw(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        if !self.scope.required.get() {
            return Vec::new();
        }

        let renderer = G_RENDERER.pin();
        if self.action == BackdropScopeAction::Begin {
            renderer.begin_backdrop_scope(ctx, self.scope.clone());
        } else {
            renderer.end_backdrop_scope(ctx, self.scope.clone());
        }

        Vec::new()
    }

    fn needs_live_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn needs_precompute_blur(&self, _ctx: &RenderContext) -> bool {
        false
    }

    fn undiscardable(&self, _ctx: &RenderContext) -> bool {
        true
    }

    fn pass_name(&self) -> &'static str {
        "BackdropScopePassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::BackdropScope
    }
}
