// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The string hash is std's `DefaultHasher` (fixed keys, so a string hashes the same for the life of the process, which is all the cache needs); the key combines the three hashes.
// `float_state()` returns an `Sp<FloatStateCache>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5).

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::mem::ManuallyDrop;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};

use crate::desktop::desktop_types::WindowSp;
use crate::log;

/// Hashes a string.
fn hash_string(s: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

/// The float cache key.
#[derive(Clone, Copy, Debug)]
pub struct FloatCacheKey {
    pub hash: u64,
}

impl FloatCacheKey {
    /// Creates the key of a window, for its initial or current size.
    pub fn new(window: &WindowSp, initial: bool) -> FloatCacheKey {
        // Base hash from class/title
        let base_hash = if initial {
            hash_string(&window.metadata().initial_app_id())
                ^ (hash_string(&window.metadata().initial_title()) << 1)
        } else {
            hash_string(&window.metadata().app_id())
                ^ (hash_string(&window.metadata().title()) << 1)
        };

        // Use empty string as default tag value
        let mut tag_value = String::new();
        if let Some(xdg_tag) = window.backend().metadata().tag {
            tag_value = xdg_tag;
        }

        // Combine hashes
        FloatCacheKey {
            hash: base_hash ^ (hash_string(&tag_value) << 2),
        }
    }
}

impl PartialEq for FloatCacheKey {
    fn eq(&self, other: &Self) -> bool {
        self.hash == other.hash
    }
}

impl Eq for FloatCacheKey {}

/// The hash of a cache key.
impl Hash for FloatCacheKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

/// The float state cache.
#[derive(Default)]
pub struct FloatStateCache {
    /// The stored sizes.
    stored_sizes: Mut<HashMap<FloatCacheKey, Vector2D>>,
}

impl Object for FloatStateCache {}
hyperwm_utils::impl_castable!(FloatStateCache);

impl FloatStateCache {
    /// Remembers the floating size of a window.
    pub fn remember(&self, window: &WindowSp, size: &Vector2D) {
        log!(
            Debug,
            "[float_state_cache] storing floating size {}x{} for window {}::{}",
            size.x,
            size.y,
            window.metadata().initial_app_id(),
            window.metadata().initial_title()
        );
        // true -> use initial app ID and title
        let id = FloatCacheKey::new(window, true);
        self.stored_sizes.with_mut(|m| m.insert(id, *size));
    }

    /// The remembered floating size of a window.
    pub fn get(&self, window: &WindowSp) -> Option<Vector2D> {
        // At startup, initial app ID and title are undefined
        // and current app ID and title are just "initial" ones.
        // false -> use current app ID and title
        let id = FloatCacheKey::new(window, false);
        log!(
            Debug,
            "[float_state_cache] Hash for window {}::{} = {}",
            window.metadata().app_id(),
            window.metadata().title(),
            id.hash
        );

        let stored = self.stored_sizes.with(|m| m.get(&id).copied());
        if let Some(size) = stored {
            log!(
                Debug,
                "[float_state_cache] got stored size {}x{} for window {}::{}",
                size.x,
                size.y,
                window.metadata().app_id(),
                window.metadata().title()
            );
            return Some(size);
        }

        None
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static FLOAT_STATE: ManuallyDrop<Sp<FloatStateCache>> = ManuallyDrop::new(make_shared(FloatStateCache::default()));
}

/// The float state cache.
pub fn float_state() -> Sp<FloatStateCache> {
    FLOAT_STATE.with(|s| Sp::clone(s))
}
