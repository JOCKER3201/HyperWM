// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// Written by config-manager (fleet Skeleton), because the layer rule list
// resolves effect names through it; unit rules keeps it.
//
// The layer rule effects are `u16` constants (the container's storage type); `layer_effects()` is thread-local.

use std::cell::RefCell;

use hyperwm_utils::memory::{Sp, make_shared};

use crate::desktop::rule::effect::effect_container::{EffectContainer, EffectStorage};

pub const LAYER_RULE_EFFECT_NONE: EffectStorage = 0;
pub const LAYER_RULE_EFFECT_NO_ANIM: EffectStorage = 1;
pub const LAYER_RULE_EFFECT_BLUR: EffectStorage = 2;
pub const LAYER_RULE_EFFECT_BLUR_POPUPS: EffectStorage = 3;
pub const LAYER_RULE_EFFECT_IGNORE_ALPHA: EffectStorage = 4;
pub const LAYER_RULE_EFFECT_DIM_AROUND: EffectStorage = 5;
pub const LAYER_RULE_EFFECT_XRAY: EffectStorage = 6;
pub const LAYER_RULE_EFFECT_ANIMATION: EffectStorage = 7;
pub const LAYER_RULE_EFFECT_ORDER: EffectStorage = 8;
pub const LAYER_RULE_EFFECT_ABOVE_LOCK: EffectStorage = 9;
pub const LAYER_RULE_EFFECT_NO_SCREEN_SHARE: EffectStorage = 10;
pub const LAYER_RULE_EFFECT_LAST_STATIC: EffectStorage = 11;

const EFFECT_STRINGS: &[&str] = &[
    "__internal_none",
    "no_anim",
    "blur",
    "blur_popups",
    "ignore_alpha",
    "dim_around",
    "xray",
    "animation",
    "order",
    "above_lock",
    "no_screen_share",
    "__internal_last_static",
];

/// The container of the layer rule effects.
pub type LayerRuleEffectContainer = EffectContainer;

thread_local! {
    static CONTAINER: RefCell<Sp<LayerRuleEffectContainer>> = const { RefCell::new(Sp::null()) };
}

/// The layer rule effects.
pub fn layer_effects() -> Sp<LayerRuleEffectContainer> {
    CONTAINER.with(|c| {
        let existing = c.borrow().clone();
        if existing.valid() {
            return existing;
        }
        let made = make_shared(EffectContainer::new(
            EFFECT_STRINGS.iter().map(|s| s.to_string()).collect(),
        ));
        *c.borrow_mut() = made.clone();
        made
    })
}
