// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// `find` gives `Option<&PressedInput>`, and `find_mut` gives the mutable form; the manager keeps the input's key and device and looks it up again after anything that can reach the state (for example after invoking a bind).
// `pressed` gives `&[PressedInput]` and `pressed_mut` gives `&mut [PressedInput]`.
// The release callbacks are taken by `take_release_callbacks` (key and device), `take_release_callbacks_for_bind` and `take_release_callbacks_for_device`; the private one taking a predicate is `take_release_callbacks_where`.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, Wp};
use hyperwm_xkb::xkbcommon::xkbcommon::{Keycode, Keysym};

use crate::devices::i_hid::IHID;
use crate::input::keys::{MODIFIER_NONE, ModifierMask};
use crate::keybinds::bind::Bind;
use crate::keybinds::key::ResolvedKey;
use crate::keybinds::registry::PBind;

/// The pressed input.
#[derive(Clone)]
pub struct PressedInput {
    pub key: ResolvedKey,
    pub modifiers_at_press: ModifierMask,
    pub forwarded: bool,
    pub captured_at_press: bool,
    pub action_code: u32,
    pub action_mouse_code: u32,
    pub action_time_ms: u32,
    pub submap_at_press: String,
    pub position_at_press: Vector2D,
    pub device: Wp<dyn IHID>,
    pub release_callbacks: Vec<Wp<Bind>>,
    pub deferred_binds: Vec<Wp<Bind>>,
    pub suppressed_binds: Vec<Wp<Bind>>,
    pub armed_release_binds: Vec<Wp<Bind>>,
}

impl Default for PressedInput {
    fn default() -> Self {
        PressedInput {
            key: ResolvedKey::default(),
            modifiers_at_press: MODIFIER_NONE,
            forwarded: true,
            captured_at_press: false,
            action_code: 0,
            action_mouse_code: 0,
            action_time_ms: 0,
            submap_at_press: String::new(),
            position_at_press: Vector2D::default(),
            device: Wp::default(),
            release_callbacks: Vec::new(),
            deferred_binds: Vec::new(),
            suppressed_binds: Vec::new(),
            armed_release_binds: Vec::new(),
        }
    }
}

/// The pending release.
#[derive(Clone, Default)]
pub struct PendingRelease {
    pub key: ResolvedKey,
    pub device: Wp<dyn IHID>,
    pub bind: PBind,
    pub action_code: u32,
    pub action_mouse_code: u32,
    pub action_time_ms: u32,
}

/// The input state.
#[derive(Default)]
pub struct InputState {
    pressed: Vec<PressedInput>,
    held_keys: Vec<ResolvedKey>,
}

impl InputState {
    /// Records a pressed input: false when the device is gone or already holds that key.
    pub fn press(&mut self, input: PressedInput) -> bool {
        let device = input.device.lock();
        if !device.valid() || self.index_of(&input.key, &device).is_some() {
            return false;
        }

        self.pressed.push(input);
        self.rebuild_held_keys();
        true
    }

    pub fn release(&mut self, key: &ResolvedKey, device: &Sp<dyn IHID>) -> Option<PressedInput> {
        let index = self.index_of(key, device)?;

        let result = self.pressed.remove(index);
        self.rebuild_held_keys();
        Some(result)
    }

    pub fn clear(&mut self) {
        self.pressed.clear();
        self.held_keys.clear();
    }

    pub fn clear_device(&mut self, device: &Sp<dyn IHID>) {
        if !device.valid() {
            return;
        }

        for i in (1..=self.pressed.len()).rev() {
            let index = i - 1;
            if self.pressed[index].device.lock() != *device {
                continue;
            }

            self.pressed.remove(index);
        }

        self.rebuild_held_keys();
    }

    /// Sets the forwarded.
    pub fn set_forwarded(
        &mut self,
        key: &ResolvedKey,
        device: &Sp<dyn IHID>,
        forwarded: bool,
    ) -> bool {
        let Some(index) = self.index_of(key, device) else {
            return false;
        };

        self.pressed[index].forwarded = forwarded;
        true
    }

    pub fn find(&self, key: &ResolvedKey, device: &Sp<dyn IHID>) -> Option<&PressedInput> {
        self.index_of(key, device).map(|i| &self.pressed[i])
    }

    /// Finds a pressed input, mutable.
    pub fn find_mut(
        &mut self,
        key: &ResolvedKey,
        device: &Sp<dyn IHID>,
    ) -> Option<&mut PressedInput> {
        let index = self.index_of(key, device)?;
        Some(&mut self.pressed[index])
    }

    pub fn take_release_callbacks(
        &mut self,
        key: &ResolvedKey,
        device: &Sp<dyn IHID>,
    ) -> Vec<PendingRelease> {
        if !device.valid() {
            return Vec::new();
        }

        self.take_release_callbacks_where(|input, _| {
            input.device.lock() == *device && Self::same_identity(&input.key, key)
        })
    }

    pub fn take_release_callbacks_for_bind(&mut self, bind: &PBind) -> Vec<PendingRelease> {
        self.take_release_callbacks_where(|_, candidate| candidate == bind)
    }

    pub fn take_release_callbacks_for_device(
        &mut self,
        device: &Sp<dyn IHID>,
    ) -> Vec<PendingRelease> {
        if !device.valid() {
            return Vec::new();
        }

        self.take_release_callbacks_where(|input, _| input.device.lock() == *device)
    }

    pub fn take_all_release_callbacks(&mut self) -> Vec<PendingRelease> {
        self.take_release_callbacks_where(|_, _| true)
    }

    /// Whether keycode down.
    pub fn is_keycode_down(&self, keycode: Keycode) -> bool {
        self.pressed.iter().any(|input| input.key.code == keycode)
    }

    /// Whether keysym down.
    pub fn is_keysym_down(&self, keysym: Keysym) -> bool {
        self.pressed.iter().any(|input| input.key.sym == keysym)
    }

    /// Whether event down.
    pub fn is_event_down(&self, event: &str) -> bool {
        self.pressed
            .iter()
            .any(|input| input.key.event.as_deref() == Some(event))
    }

    pub fn pressed(&self) -> &[PressedInput] {
        &self.pressed
    }

    /// The pressed inputs, mutable.
    pub fn pressed_mut(&mut self) -> &mut [PressedInput] {
        &mut self.pressed
    }

    pub fn held_keys(&self) -> &[ResolvedKey] {
        &self.held_keys
    }

    /// The index of the pressed input of a key and device.
    fn index_of(&self, key: &ResolvedKey, device: &Sp<dyn IHID>) -> Option<usize> {
        if !device.valid() {
            return None;
        }

        self.pressed
            .iter()
            .position(|p| p.device.lock() == *device && Self::same_identity(&p.key, key))
    }

    /// Whether two keys are the same input: the same event, or the same non-zero code.
    fn same_identity(lhs: &ResolvedKey, rhs: &ResolvedKey) -> bool {
        if lhs.event.is_some() || rhs.event.is_some() {
            return lhs.event.is_some() && rhs.event.is_some() && lhs.event == rhs.event;
        }

        lhs.code != 0 && lhs.code == rhs.code
    }

    /// Whether two held keys are equivalent: the same event, or the same code, symbol and modifier.
    fn equivalent_held_key(lhs: &ResolvedKey, rhs: &ResolvedKey) -> bool {
        if lhs.event.is_some() || rhs.event.is_some() {
            return lhs.event.is_some() && rhs.event.is_some() && lhs.event == rhs.event;
        }

        lhs.code == rhs.code && lhs.sym == rhs.sym && lhs.modifier == rhs.modifier
    }

    /// Takes the release callbacks that the predicate accepts.
    fn take_release_callbacks_where(
        &mut self,
        mut predicate: impl FnMut(&PressedInput, &PBind) -> bool,
    ) -> Vec<PendingRelease> {
        let mut result = Vec::new();

        for input in self.pressed.iter_mut() {
            // the input's own list is taken out first, because the predicate reads the input
            let callbacks = std::mem::take(&mut input.release_callbacks);
            let mut kept = Vec::with_capacity(callbacks.len());

            for weak in callbacks {
                let bind = weak.lock();
                if !bind.valid() {
                    continue;
                }
                if !predicate(input, &bind) {
                    kept.push(weak);
                    continue;
                }

                result.push(PendingRelease {
                    key: input.key.clone(),
                    device: input.device.clone(),
                    bind,
                    action_code: input.action_code,
                    action_mouse_code: input.action_mouse_code,
                    action_time_ms: input.action_time_ms,
                });
            }

            input.release_callbacks = kept;
        }

        result
    }

    /// Rebuilds the list of held keys from the pressed inputs.
    fn rebuild_held_keys(&mut self) {
        self.held_keys.clear();
        for input in &self.pressed {
            if !self
                .held_keys
                .iter()
                .any(|key| Self::equivalent_held_key(key, &input.key))
            {
                self.held_keys.push(input.key.clone());
            }
        }
    }
}
