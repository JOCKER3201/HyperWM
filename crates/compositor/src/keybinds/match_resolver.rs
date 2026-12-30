// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.

use crate::keybinds::bind::{BindEventContext, BindMatch, PBind};

/// The bind match candidate.
#[derive(Clone, Default)]
pub struct BindMatchCandidate {
    pub bind: PBind,
    pub match_: BindMatch,
}

/// The chord match resolution.
#[derive(Clone, Default)]
pub struct ChordMatchResolution {
    pub immediate: Vec<PBind>,
    pub deferred: Vec<PBind>,
    pub partial: Vec<PBind>,
}

pub fn resolve_chord_matches(
    candidates: &[BindMatchCandidate],
    context: &BindEventContext,
) -> ChordMatchResolution {
    let mut result = ChordMatchResolution::default();

    for candidate in candidates {
        if candidate.match_ == BindMatch::Partial {
            result.partial.push(candidate.bind.clone());
            continue;
        }

        if candidate.match_ != BindMatch::Full {
            continue;
        }

        let shadowed_by_longer_full = candidates.iter().any(|other| {
            other.match_ == BindMatch::Full
                && candidate.bind != other.bind
                && candidate.bind.is_sub_chord_of(&other.bind, context)
        });
        if shadowed_by_longer_full {
            continue;
        }

        let extendable = context.pressed
            && candidates.iter().any(|other| {
                other.match_ == BindMatch::Partial
                    && candidate.bind.is_sub_chord_of(&other.bind, context)
            });
        if extendable {
            result.deferred.push(candidate.bind.clone());
        } else {
            result.immediate.push(candidate.bind.clone());
        }
    }

    result
}
