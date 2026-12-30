// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit keybinds; docs/DESKTOP.md.
//
// `InputRef` is the key and device that find a pressed input; every access looks the input up again, after anything that can change the state.
// The held keys of the contexts are a copy taken when the context is made, so a bind that changes the input state cannot leave a slice dangling.
// The two timers' callbacks reach the manager through `keybinds::mgr()`, fetched when the timer fires (the manager is a process singleton).
// `on_key_event` takes the key event it always carries (`KeyboardKeyEvent`).
// The input capture, shortcuts inhibit and data protocols are read with `try_pin`: a protocol that does not exist captures, inhibits and aborts nothing.
// The interval of the timers is clamped at zero where a negative number of milliseconds would result.
// A keyboard without xkb states makes `on_key_event` panic with a message.
// `update_xkb_translation_state` uses the empty path when no config manager is set (no manager: no current config path).

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_config::macros::STRVAL_EMPTY;
use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;
use hyperwm_utils::utils::scope_guard::ScopeGuard;
use hyperwm_xkb::context::xkb_context_new;
use hyperwm_xkb::keymap::{xkb_keymap_new_from_file, xkb_keymap_new_from_names2};
use hyperwm_xkb::state::{State as XkbState, xkb_state_key_get_one_sym, xkb_state_new};
use hyperwm_xkb::xkbcommon::xkbcommon::{
    Keysym, RuleNames, XKB_CONTEXT_NO_FLAGS, XKB_KEYMAP_COMPILE_NO_FLAGS, XKB_KEYMAP_FORMAT_TEXT_V2,
};
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::{
    XKB_KEY_Alt_L, XKB_KEY_Alt_R, XKB_KEY_Caps_Lock, XKB_KEY_Control_L, XKB_KEY_Control_R,
    XKB_KEY_Escape, XKB_KEY_Num_Lock, XKB_KEY_Shift_L, XKB_KEY_Shift_R, XKB_KEY_Super_L,
    XKB_KEY_Super_R, XKB_KEY_XF86Switch_VT_1, XKB_KEY_XF86Switch_VT_12,
};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_manager;
use crate::config::config_value::ConfigValue;
use crate::config::shared::actions::config_actions;
use crate::devices::i_hid::IHID;
use crate::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent};
use crate::devices::i_pointer::{IPointer, PointerAxisEvent, PointerButtonEvent};
use crate::error_overlay::overlay::{colors, overlay};
use crate::event::event_bus::bus;
use crate::helpers::misc_functions::absolute_path;
use crate::helpers::time::timer::Timer;
use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CAPS, MODIFIER_CTRL, MODIFIER_META, MODIFIER_MOD2, MODIFIER_SHIFT,
    ModifierMask,
};
use crate::keybinds::bind::{
    BIND_FLAG_ALLOW_INPUT_CAPTURE, BIND_FLAG_AUTO_CONSUMING, BIND_FLAG_CATCH_ALL, BIND_FLAG_CLICK,
    BIND_FLAG_DONT_INHIBIT, BIND_FLAG_DRAG, BIND_FLAG_LOCKED, BIND_FLAG_LONG_PRESS,
    BIND_FLAG_NON_CONSUMING, BIND_FLAG_RELEASE, BIND_FLAG_REPEAT, BIND_FLAG_TRANSPARENT, Bind,
    BindEventContext, BindFollowUp, BindMatch, BindResult,
};
use crate::keybinds::input_state::{InputState, PendingRelease, PressedInput};
use crate::keybinds::key::ResolvedKey;
use crate::keybinds::match_resolver::{BindMatchCandidate, resolve_chord_matches};
use crate::keybinds::registry::{PBind, Registry};
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::input_manager::{ClickBehaviorMode, G_INPUT_MANAGER};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::pointer::pointer_manager;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::input_capture::PROTO_INPUT_CAPTURE;
use crate::protocols::shortcuts_inhibit::PROTO_SHORTCUTS_INHIBIT;

/// The name a tablet mode switch's binds answer to besides the device's own
/// (`switch:on:tablet-mode`, ...), HyperDE's patch 0002.
const TABLET_MODE_SWITCH: &str = "tablet-mode";

thread_local! {
    static PSCROLLEVENTDELAY: ConfigValue<Integer> = ConfigValue::new("binds:scroll_event_delay");
    static PDISABLEINHIBIT: ConfigValue<Integer> = ConfigValue::new("binds:disable_keybind_grabbing");
    static PDRAGTHRESHOLD: ConfigValue<Integer> = ConfigValue::new("binds:drag_threshold");
    static PFILEPATH: ConfigValue<String> = ConfigValue::new("input:kb_file");
    static PRULES: ConfigValue<String> = ConfigValue::new("input:kb_rules");
    static PMODEL: ConfigValue<String> = ConfigValue::new("input:kb_model");
    static PLAYOUT: ConfigValue<String> = ConfigValue::new("input:kb_layout");
    static PVARIANT: ConfigValue<String> = ConfigValue::new("input:kb_variant");
    static POPTIONS: ConfigValue<String> = ConfigValue::new("input:kb_options");
}

fn disable_inhibit() -> bool {
    PDISABLEINHIBIT.with(|p| p.get()) != 0
}

fn input_captured() -> bool {
    PROTO_INPUT_CAPTURE
        .try_pin()
        .is_some_and(|p| p.is_captured())
}

fn shortcuts_inhibited() -> bool {
    PROTO_SHORTCUTS_INHIBIT
        .try_pin()
        .is_some_and(|p| p.is_inhibited())
}

#[allow(non_upper_case_globals)] // the keysym constants are named as libxkbcommon's
fn modifier_from_xkb(sym: Keysym) -> Option<ModifierMask> {
    match sym {
        XKB_KEY_Super_L | XKB_KEY_Super_R => Some(MODIFIER_META),
        XKB_KEY_Alt_L | XKB_KEY_Alt_R => Some(MODIFIER_ALT),
        XKB_KEY_Control_L | XKB_KEY_Control_R => Some(MODIFIER_CTRL),
        XKB_KEY_Shift_L | XKB_KEY_Shift_R => Some(MODIFIER_SHIFT),
        XKB_KEY_Caps_Lock => Some(MODIFIER_CAPS),
        XKB_KEY_Num_Lock => Some(MODIFIER_MOD2),
        _ => None,
    }
}

/// The timed batch.
#[derive(Default)]
struct TimedBatch {
    binds: Vec<Wp<Bind>>,
    trigger: ResolvedKey,
    device: Wp<dyn IHID>,
    keyboard: Wp<dyn IKeyboard>,
    has_device: bool,
    requires_held_input: bool,
}

impl TimedBatch {
    fn empty(&self) -> bool {
        self.binds.is_empty()
    }

    fn clear(&mut self) {
        self.binds.clear();
        self.trigger = ResolvedKey::default();
        self.device.reset();
        self.keyboard.reset();
        self.has_device = false;
        self.requires_held_input = false;
    }
}

/// The key and the device that find a pressed input in the input state: what
/// the state's `find` returns.
#[derive(Clone)]
struct InputRef {
    key: ResolvedKey,
    device: Sp<dyn IHID>,
}

/// Whether `list` holds `bind`.
fn holds_bind(list: &[Wp<Bind>], bind: &PBind) -> bool {
    list.iter().any(|weak| weak.lock() == *bind)
}

/// The keybind manager.
pub struct KeybindManager {
    registry: Registry,
    input_state: Mut<InputState>,
    shadowed: Mut<HashSet<Wp<Bind>>>,
    long_press_timer: Sp<EventLoopTimer>,
    repeat_timer: Sp<EventLoopTimer>,
    long_press: Mut<TimedBatch>,
    repeat: Mut<TimedBatch>,
    repeat_rate: Mut<u32>,
    scroll_timer: Mut<Timer>,
    timers_registered: Mut<bool>,
    repeat_generation: Mut<u64>,
    xkb_translation_state: Mut<Option<Rc<XkbState>>>,
}

impl Object for KeybindManager {
    /// Releases the resources of the object.
    fn destructor(&self) {
        // xkb_state_unref: the Rc drops with the field.
        // the flag is read first: a manager made without an event loop (a
        // configuration loaded in a test, `Keybinds::mgr()`'s lazy creation) has
        // no timers to remove and must not touch a global when it is dropped with
        // its thread's locals.
        if !self.timers_registered.get() || !G_EVENT_LOOP_MANAGER.valid() {
            return;
        }

        if self.long_press_timer.valid() {
            G_EVENT_LOOP_MANAGER
                .pin()
                .remove_timer(self.long_press_timer.clone());
        }
        if self.repeat_timer.valid() {
            G_EVENT_LOOP_MANAGER
                .pin()
                .remove_timer(self.repeat_timer.clone());
        }
    }
}
hyperwm_utils::impl_castable!(KeybindManager);

impl Default for KeybindManager {
    fn default() -> Self {
        Self::new()
    }
}

impl KeybindManager {
    pub fn new() -> Self {
        let mut scroll_timer = Timer::default();
        scroll_timer.reset();

        let long_press_timer = make_shared(EventLoopTimer::new(
            None,
            Rc::new(|_self: Sp<EventLoopTimer>| {
                if let Some(this) = mgr().try_pin() {
                    this.on_long_press_timer();
                }
            }),
        ));

        let repeat_timer = make_shared(EventLoopTimer::new(
            None,
            Rc::new(|self_: Sp<EventLoopTimer>| {
                if let Some(this) = mgr().try_pin() {
                    this.on_repeat_timer(self_);
                }
            }),
        ));

        let timers_registered = if G_EVENT_LOOP_MANAGER.valid() {
            G_EVENT_LOOP_MANAGER
                .pin()
                .add_timer(long_press_timer.clone());
            G_EVENT_LOOP_MANAGER.pin().add_timer(repeat_timer.clone());
            true
        } else {
            false
        };

        KeybindManager {
            registry: Registry::default(),
            input_state: Mut::new(InputState::default()),
            shadowed: Mut::new(HashSet::new()),
            long_press_timer,
            repeat_timer,
            long_press: Mut::new(TimedBatch::default()),
            repeat: Mut::new(TimedBatch::default()),
            repeat_rate: Mut::new(50),
            scroll_timer: Mut::new(scroll_timer),
            timers_registered: Mut::new(timers_registered),
            repeat_generation: Mut::new(0),
            xkb_translation_state: Mut::new(None),
        }
    }

    /// The long press timer's callback.
    fn on_long_press_timer(&self) {
        if self.long_press.with(|b| b.empty()) {
            return;
        }

        let keyboard = self.long_press.with(|b| b.keyboard.lock());
        if keyboard.valid() && !keyboard.keyboard_base().allow_binds.get() {
            self.long_press.with_mut(|b| b.clear());
            return;
        }

        let device = self.long_press.with(|b| b.device.lock());
        let (has_device, requires_held_input, trigger) = self
            .long_press
            .with(|b| (b.has_device, b.requires_held_input, b.trigger.clone()));
        if (has_device && !device.valid())
            || (requires_held_input && self.input_ref(&trigger, &device).is_none())
        {
            self.long_press.with_mut(|b| b.clear());
            return;
        }

        let binds = self.long_press.with(|b| b.binds.clone());
        self.long_press.with_mut(|b| b.clear());
        for weak in binds {
            let bind = weak.lock();
            let pressed_input = self.input_ref(&trigger, &device);
            if bind.valid()
                && self.can_invoke_now(&bind)
                && (pressed_input.is_some() || !requires_held_input)
            {
                self.invoke_bind(&bind, true, pressed_input);
            }
        }
    }

    /// The repeat timer's callback.
    fn on_repeat_timer(&self, self_: Sp<EventLoopTimer>) {
        if self.repeat.with(|b| b.empty()) || self.repeat_rate.get() == 0 {
            return;
        }

        let keyboard = self.repeat.with(|b| b.keyboard.lock());
        if keyboard.valid() && !keyboard.keyboard_base().allow_binds.get() {
            self.repeat.with_mut(|b| b.clear());
            return;
        }

        let device = self.repeat.with(|b| b.device.lock());
        let (has_device, requires_held_input, trigger) = self
            .repeat
            .with(|b| (b.has_device, b.requires_held_input, b.trigger.clone()));
        if (has_device && !device.valid())
            || (requires_held_input && self.input_ref(&trigger, &device).is_none())
        {
            self.repeat.with_mut(|b| b.clear());
            return;
        }

        self.repeat.with_mut(|b| {
            hyperwm_utils::memory::erase_if(&mut b.binds, |weak| {
                !weak.valid() || !weak.try_pin().is_some_and(|bind| bind.enabled())
            });
        });
        let binds = self.repeat.with(|b| b.binds.clone());
        let generation = self.repeat_generation.get();
        for weak in binds {
            let pressed_input = self.input_ref(&trigger, &device);
            if pressed_input.is_none() && requires_held_input {
                break;
            }

            let bind = weak.lock();
            if bind.valid() && self.can_invoke_now(&bind) {
                self.invoke_bind(&bind, true, pressed_input);
            }
        }

        if !self.repeat.with(|b| b.empty()) && generation == self.repeat_generation.get() {
            self_.update_timeout(Some(Duration::from_millis(
                1000 / u64::from(self.repeat_rate.get()),
            )));
        }
    }

    pub fn add_bind(&self, bind: Bind) -> PBind {
        self.cancel_timed_binds();
        self.registry.add(bind)
    }

    pub fn remove_bind(&self, bind: &PBind) -> bool {
        self.cancel_timed_binds();
        let releases = self
            .input_state
            .with_mut(|s| s.take_release_callbacks_for_bind(bind));
        self.invoke_release_callbacks(releases);
        self.shadowed.with_mut(|s| s.remove(&bind.downgrade()));
        self.registry.remove(bind)
    }

    pub fn remove_binds(&self, display_key: &str) -> usize {
        self.cancel_timed_binds();
        for bind in self.registry.find_by_display_key(display_key) {
            let releases = self
                .input_state
                .with_mut(|s| s.take_release_callbacks_for_bind(&bind));
            self.invoke_release_callbacks(releases);
        }
        let removed = self.registry.remove_by_display_key(display_key);
        self.shadow_binds(None, &Sp::null());
        removed
    }

    pub fn clear_binds(&self) {
        self.cancel_timed_binds();
        let releases = self
            .input_state
            .with_mut(|s| s.take_all_release_callbacks());
        self.invoke_release_callbacks(releases);
        self.shadowed.with_mut(|s| s.clear());
        self.registry.clear();
    }

    /// Handles a key event: whether the key
    /// passes on to the client.
    pub fn on_key_event(&self, event: &KeyboardKeyEvent, keyboard: Sp<dyn IKeyboard>) -> bool {
        if !G_COMPOSITOR.pin().session_active.get() {
            let releases = self
                .input_state
                .with_mut(|s| s.take_all_release_callbacks());
            self.invoke_release_callbacks(releases);
            self.input_state.with_mut(|s| s.clear());
            self.cancel_timed_binds();
            return true;
        }

        if !keyboard.keyboard_base().allow_binds.get() {
            return true;
        }

        if self.xkb_translation_state.get().is_none() {
            self.update_xkb_translation_state();
            if self.xkb_translation_state.get().is_none() {
                return true;
            }
        }

        let keycode = event.keycode + 8;
        let base = keyboard.keyboard_base();
        let sym_state = if base.resolve_binds_by_sym.get() {
            base.xkb_sym_state.get()
        } else {
            self.xkb_translation_state.get()
        };
        let keysym = xkb_state_key_get_one_sym(
            &sym_state.expect("the keyboard has no xkb symbol state"),
            keycode,
        );
        let internal = xkb_state_key_get_one_sym(
            &base.xkb_state.get().expect("the keyboard has no xkb state"),
            keycode,
        );

        if keysym == XKB_KEY_Escape || internal == XKB_KEY_Escape {
            if let Some(data) = PROTO_DATA.try_pin() {
                data.abort_dnd_if_present();
            }
        }

        if !input_captured() && self.handle_internal_keybinds(internal) {
            return false;
        }

        let modifiers = G_INPUT_MANAGER.pin().get_mods_from_all_kbs();

        let actions = config_actions::state();
        actions.time_last_ms.set(event.time_ms);
        actions.last_code.set(keycode);
        actions.last_mouse_code.set(0);

        let drag_was_active = G_LAYOUT_MANAGER.pin().end_drag_target();
        self.cancel_timed_binds();

        let key_as_mod = modifier_from_xkb(keysym);

        let key = ResolvedKey {
            sym: keysym,
            code: keycode,
            modifier: key_as_mod,
            event: None,
        };

        let device: Sp<dyn IHID> = upcast!(keyboard, dyn IHID);

        if event.state == wayland::WlKeyboardKeyState::PRESSED {
            let pressed = self.input_state.with_mut(|s| {
                s.press(PressedInput {
                    key: key.clone(),
                    modifiers_at_press: modifiers,
                    forwarded: true,
                    captured_at_press: input_captured(),
                    action_code: keycode,
                    action_time_ms: event.time_ms,
                    submap_at_press: self.current_submap(),
                    position_at_press: pointer_manager::mgr().pin().untransformed_position(),
                    device: device.downgrade(),
                    ..PressedInput::default()
                })
            });
            if !pressed {
                let existing_forwarded = self
                    .input_state
                    .with(|s| s.find(&key, &device).map(|e| e.forwarded));
                return existing_forwarded.unwrap_or(true) && !drag_was_active;
            }

            let pressed_input = self.input_ref(&key, &device);
            let held_keys = self.held_keys();
            let result = self.process_event(
                &BindEventContext {
                    held_keys: &held_keys,
                    trigger: Some(key.clone()),
                    modifiers_now: modifiers,
                    modifiers_at_press: modifiers,
                    pressed: true,
                    device: device.clone(),
                    submap: self.current_submap(),
                },
                &keyboard,
                pressed_input,
            );

            let forwarded = result.pass_event;
            self.input_state
                .with_mut(|s| s.set_forwarded(&key, &device, forwarded));
            if !forwarded {
                self.shadow_binds(Some(&key), &device);
            }

            return forwarded && !drag_was_active;
        }

        let Some(pressed_input) = self.input_state.with(|s| s.find(&key, &device).cloned()) else {
            log!(Err, "Keybind release had no matching press record");
            let held_keys = self.held_keys();
            let result = self.process_event(
                &BindEventContext {
                    held_keys: &held_keys,
                    trigger: Some(key.clone()),
                    modifiers_now: modifiers,
                    modifiers_at_press: modifiers,
                    pressed: false,
                    device: device.clone(),
                    submap: self.current_submap(),
                },
                &keyboard,
                None,
            );
            return result.pass_event && !drag_was_active;
        };

        let forwarded = pressed_input.forwarded;
        self.invoke_deferred_binds(&pressed_input.key, &device, &keyboard);
        let Some(pressed_input) = self.input_state.with(|s| s.find(&key, &device).cloned()) else {
            self.shadow_binds(None, &Sp::null());
            return forwarded && !drag_was_active;
        };

        let held_keys = self.held_keys();
        self.process_event(
            &BindEventContext {
                held_keys: &held_keys,
                trigger: Some(pressed_input.key.clone()),
                modifiers_now: modifiers,
                modifiers_at_press: pressed_input.modifiers_at_press,
                pressed: false,
                device: device.clone(),
                submap: pressed_input.submap_at_press.clone(),
            },
            &keyboard,
            self.input_ref(&key, &device),
        );
        self.input_state.with_mut(|s| s.release(&key, &device));
        self.shadow_binds(None, &Sp::null());
        forwarded && !drag_was_active
    }

    /// Handles an axis event: whether the axis event passes on.
    pub fn on_axis_event(&self, event: &PointerAxisEvent, pointer: Sp<dyn IPointer>) -> bool {
        if self.scroll_timer.with(|t| t.get_millis()) < PSCROLLEVENTDELAY.with(|p| p.get()) as f32 {
            return true;
        }

        self.scroll_timer.with_mut(|t| t.reset());
        self.cancel_timed_binds();

        let mut name: Option<&str> = None;
        if event.source == wayland::WlPointerAxisSource::WHEEL
            && event.axis == wayland::WlPointerAxis::VERTICAL_SCROLL
        {
            name = Some(if event.delta > 0.0 {
                "mouse_down"
            } else {
                "mouse_up"
            });
        } else if event.source == wayland::WlPointerAxisSource::WHEEL
            && event.axis == wayland::WlPointerAxis::HORIZONTAL_SCROLL
        {
            name = Some(if event.delta < 0.0 {
                "mouse_left"
            } else {
                "mouse_right"
            });
        }

        let Some(name) = name else {
            return true;
        };

        let key = ResolvedKey {
            event: Some(name.to_string()),
            ..ResolvedKey::default()
        };
        let held_keys = self.held_keys();
        let result = self.process_event(
            &BindEventContext {
                held_keys: &held_keys,
                trigger: Some(key),
                modifiers_now: G_INPUT_MANAGER.pin().get_mods_from_all_kbs(),
                pressed: true,
                device: upcast!(pointer, dyn IHID),
                submap: self.current_submap(),
                ..BindEventContext::default()
            },
            &Sp::null(),
            None,
        );

        if !result.pass_event {
            self.shadow_binds(None, &Sp::null());
        }

        result.pass_event
    }

    /// Handles a button event (`captured` is false by default):
    /// whether the button passes on.
    pub fn on_mouse_event(
        &self,
        event: &PointerButtonEvent,
        pointer: Sp<dyn IPointer>,
        captured: bool,
    ) -> bool {
        let modifiers = G_INPUT_MANAGER.pin().get_mods_from_all_kbs();
        let key = ResolvedKey {
            event: Some(format!("mouse:{}", event.button)),
            ..ResolvedKey::default()
        };

        let actions = config_actions::state();
        actions.last_mouse_code.set(event.button);
        actions.last_code.set(0);
        actions.time_last_ms.set(event.time_ms);

        let drag_was_active = if captured {
            false
        } else {
            G_LAYOUT_MANAGER.pin().end_drag_target()
        };
        self.cancel_timed_binds();

        let device: Sp<dyn IHID> = upcast!(pointer, dyn IHID);

        if event.state == wayland::WlPointerButtonState::PRESSED {
            let pressed = self.input_state.with_mut(|s| {
                s.press(PressedInput {
                    key: key.clone(),
                    modifiers_at_press: modifiers,
                    forwarded: true,
                    captured_at_press: captured,
                    action_mouse_code: event.button,
                    action_time_ms: event.time_ms,
                    submap_at_press: self.current_submap(),
                    position_at_press: pointer_manager::mgr().pin().untransformed_position(),
                    device: device.downgrade(),
                    ..PressedInput::default()
                })
            });
            if !pressed {
                let existing_forwarded = self
                    .input_state
                    .with(|s| s.find(&key, &device).map(|e| e.forwarded));
                return existing_forwarded.unwrap_or(true) && !drag_was_active;
            }

            let pressed_input = self.input_ref(&key, &device);
            let held_keys = self.held_keys();
            let result = self.process_event(
                &BindEventContext {
                    held_keys: &held_keys,
                    trigger: Some(key.clone()),
                    modifiers_now: modifiers,
                    modifiers_at_press: modifiers,
                    pressed: true,
                    device: device.clone(),
                    submap: self.current_submap(),
                },
                &Sp::null(),
                pressed_input,
            );

            self.input_state
                .with_mut(|s| s.set_forwarded(&key, &device, result.pass_event));
            if !result.pass_event {
                self.shadow_binds(None, &Sp::null());
            }
            return result.pass_event && !drag_was_active;
        }

        let Some(pressed_input) = self.input_state.with(|s| s.find(&key, &device).cloned()) else {
            return !drag_was_active;
        };

        let forwarded = pressed_input.forwarded;
        self.invoke_deferred_binds(&pressed_input.key, &device, &Sp::null());
        let Some(pressed_input) = self.input_state.with(|s| s.find(&key, &device).cloned()) else {
            self.shadow_binds(None, &Sp::null());
            return forwarded && !drag_was_active;
        };

        let held_keys = self.held_keys();
        self.process_event(
            &BindEventContext {
                held_keys: &held_keys,
                trigger: Some(key.clone()),
                modifiers_now: modifiers,
                modifiers_at_press: pressed_input.modifiers_at_press,
                pressed: false,
                device: device.clone(),
                submap: pressed_input.submap_at_press.clone(),
            },
            &Sp::null(),
            self.input_ref(&key, &device),
        );
        self.input_state.with_mut(|s| s.release(&key, &device));
        self.shadow_binds(None, &Sp::null());
        forwarded && !drag_was_active
    }

    /// The body shared by `on_switch_event`, `on_switch_on_event` and
    /// `on_switch_off_event`: a switch event is a press of the event key `ev`.
    fn on_switch_key(&self, ev: String) {
        let key = ResolvedKey {
            event: Some(ev),
            ..ResolvedKey::default()
        };
        self.cancel_timed_binds();
        let held_keys = self.held_keys();
        self.process_event(
            &BindEventContext {
                held_keys: &held_keys,
                trigger: Some(key),
                modifiers_now: G_INPUT_MANAGER.pin().get_mods_from_all_kbs(),
                pressed: true,
                submap: self.current_submap(),
                ..BindEventContext::default()
            },
            &Sp::null(),
            None,
        );
    }

    pub fn on_switch_event(&self, switch_name: &str) {
        self.on_switch_key(format!("switch:{switch_name}"));
    }

    pub fn on_switch_on_event(&self, switch_name: &str) {
        self.on_switch_key(format!("switch:on:{switch_name}"));
    }

    pub fn on_switch_off_event(&self, switch_name: &str) {
        self.on_switch_key(format!("switch:off:{switch_name}"));
    }

    /// Tablet mode switch binds: a tablet mode switch is a different input
    /// device on every convertible, so
    /// besides its own name's binds it also fires `switch:tablet-mode`,
    /// `switch:on:tablet-mode` and `switch:off:tablet-mode`. The new-switch
    /// listener (unit input-core) calls this for switches libinput reports as
    /// tablet mode switches, after the device's own name's events.
    pub fn on_tablet_mode_switch(&self, enable: bool) {
        // Tablet mode switches go by many names, so their binds also answer to one name, whichever device it is.
        self.on_switch_event(TABLET_MODE_SWITCH);
        if enable {
            self.on_switch_on_event(TABLET_MODE_SWITCH);
        } else {
            self.on_switch_off_event(TABLET_MODE_SWITCH);
        }
    }

    pub fn on_device_removed(&self, device: &Sp<dyn IHID>) {
        self.cancel_timed_binds();
        let releases = self
            .input_state
            .with_mut(|s| s.take_release_callbacks_for_device(device));
        self.invoke_release_callbacks(releases);
        self.input_state.with_mut(|s| s.clear_device(device));
        self.shadow_binds(None, &Sp::null());
    }

    fn process_event(
        &self,
        context: &BindEventContext,
        keyboard: &Sp<dyn IKeyboard>,
        pressed_input: Option<InputRef>,
    ) -> BindResult {
        let inhibited = !disable_inhibit() && shortcuts_inhibited();
        let mut claimed = false;
        let mut aggregate = BindResult::default();
        let mut hits: Vec<PBind> = Vec::new();
        let mut long_press_hits: Vec<PBind> = Vec::new();
        let mut catch_alls: Vec<PBind> = Vec::new();
        let mut candidates: Vec<BindMatchCandidate> = Vec::new();
        let mut release_follow_ups: HashSet<Wp<Bind>> = HashSet::new();
        let input_key = pressed_input.as_ref().map(|i| i.key.clone());
        let input_device: Sp<dyn IHID> = pressed_input
            .as_ref()
            .map(|i| i.device.clone())
            .unwrap_or_default();

        if !context.pressed
            && let Some(input) = &pressed_input
        {
            let releases = self
                .input_state
                .with_mut(|s| s.take_release_callbacks(&input.key, &input.device));
            for release in releases {
                release_follow_ups.insert(release.bind.downgrade());
                hits.push(release.bind);
            }
        }

        // The input as it is while the binds are matched: nothing in this loop changes it.
        let input_snapshot: Option<PressedInput> = pressed_input.as_ref().and_then(|i| {
            self.input_state
                .with(|s| s.find(&i.key, &i.device).cloned())
        });

        for bind in self.registry.binds() {
            if !self.can_invoke_now(&bind) {
                continue;
            }
            if !context.pressed
                && let Some(input) = &input_snapshot
                && input.captured_at_press
                && !bind.has_flag(BIND_FLAG_ALLOW_INPUT_CAPTURE)
            {
                continue;
            }
            if !context.pressed
                && let Some(input) = &input_snapshot
                && self.is_suppressed(input, &bind)
            {
                continue;
            }
            if !context.pressed
                && bind.has_flag(BIND_FLAG_RELEASE)
                && bind.chord_size() > 1
                && !input_snapshot
                    .as_ref()
                    .is_some_and(|input| holds_bind(&input.armed_release_binds, &bind))
            {
                continue;
            }

            if bind.has_flag(BIND_FLAG_CATCH_ALL) {
                if context.pressed && bind.matches_context(context) {
                    catch_alls.push(bind);
                }
                continue;
            }

            let match_ = bind.matches(context);

            if match_ == BindMatch::None {
                continue;
            }

            if match_ == BindMatch::Full
                && !context.pressed
                && let Some(input) = &input_snapshot
            {
                let drag_threshold = PDRAGTHRESHOLD.with(|p| p.get()) as f64;
                let threshold_reached = input
                    .position_at_press
                    .distance_sq(&pointer_manager::mgr().pin().untransformed_position())
                    > drag_threshold.powi(2);
                // the drag controller is asked only by the binds that care (the conditions short-circuit)
                let drag_threshold_reached = || {
                    G_LAYOUT_MANAGER
                        .pin()
                        .drag_controller()
                        .drag_threshold_reached()
                };
                if bind.has_flag(BIND_FLAG_CLICK) && (drag_threshold_reached() || threshold_reached)
                {
                    continue;
                }
                if bind.has_flag(BIND_FLAG_DRAG) && !drag_threshold_reached() && !threshold_reached
                {
                    continue;
                }
            }

            candidates.push(BindMatchCandidate { bind, match_ });
        }

        let resolution = resolve_chord_matches(&candidates, context);

        for bind in &resolution.partial {
            if context.pressed
                && let Some(input) = &pressed_input
                && bind.has_flag(BIND_FLAG_RELEASE)
                && bind.chord_size() > 1
                && bind.is_fully_held(context)
            {
                self.with_input_mut(input, |p| {
                    if !holds_bind(&p.armed_release_binds, bind) {
                        p.armed_release_binds.push(bind.downgrade());
                    }
                });
                self.suppress_sub_chords(bind, context);
            }

            if context.pressed
                && (bind.has_flag(BIND_FLAG_NON_CONSUMING)
                    || bind.has_flag(BIND_FLAG_AUTO_CONSUMING))
            {
                continue;
            }

            claimed = true;
        }

        if context.pressed
            && let Some(input) = &pressed_input
        {
            for bind in &resolution.deferred {
                if bind.chord_size() > 1 {
                    self.suppress_sub_chords(bind, context);
                }

                self.with_input_mut(input, |p| {
                    if !holds_bind(&p.deferred_binds, bind) {
                        p.deferred_binds.push(bind.downgrade());
                    }
                });
            }
            claimed |= !resolution.deferred.is_empty();
        }

        for bind in &resolution.immediate {
            if bind.chord_size() > 1 {
                self.suppress_sub_chords(bind, context);
            }

            if context.pressed && bind.has_flag(BIND_FLAG_LONG_PRESS) {
                long_press_hits.push(bind.clone());
                continue;
            }

            if !hits.contains(bind) {
                hits.push(bind.clone());
            }
        }

        if candidates.is_empty() && hits.is_empty() {
            for bind in &catch_alls {
                hits.push(bind.clone());
            }
        }

        if !long_press_hits.is_empty() {
            self.schedule_long_press(&long_press_hits, context, keyboard, pressed_input.is_some());
        }

        let mut repeat_hits: Vec<PBind> = Vec::new();
        for bind in &hits {
            if !release_follow_ups.contains(&bind.downgrade()) && !self.can_invoke_now(bind) {
                continue;
            }

            let live_pressed_input = input_key
                .as_ref()
                .and_then(|key| self.input_ref(key, &input_device));
            let result = self.invoke_bind(bind, context.pressed, live_pressed_input);
            if !result.success {
                aggregate.success = false;
                if !result.error.is_empty() {
                    if !aggregate.error.is_empty() {
                        aggregate.error.push_str("; ");
                    }
                    aggregate.error.push_str(&result.error);
                }
            }

            let consumes = !bind.has_flag(BIND_FLAG_NON_CONSUMING)
                && (!bind.has_flag(BIND_FLAG_AUTO_CONSUMING) || result.success)
                && !result.pass_event;
            claimed |= consumes;

            if context.pressed && bind.has_flag(BIND_FLAG_REPEAT) && self.can_invoke_now(bind) {
                repeat_hits.push(bind.clone());
            }
        }

        if !repeat_hits.is_empty() {
            self.schedule_repeat(&repeat_hits, context, keyboard, pressed_input.is_some());
        }

        if !input_captured() && !G_LAYOUT_MANAGER.pin().drag_controller().target().valid() {
            G_LAYOUT_MANAGER
                .pin()
                .drag_controller()
                .reset_drag_threshold_reached();
        }
        aggregate.pass_event = !claimed;
        if !claimed && inhibited {
            aggregate.success = false;
            if aggregate.error.is_empty() {
                aggregate.error = "Keybind handling is disabled due to an inhibitor".to_string();
            }
        }

        aggregate
    }

    fn invoke_bind(
        &self,
        bind: &PBind,
        pressed: bool,
        pressed_input: Option<InputRef>,
    ) -> BindResult {
        let input_key = pressed_input.as_ref().map(|i| i.key.clone());
        let input_device: Sp<dyn IHID> = pressed_input
            .as_ref()
            .map(|i| i.device.clone())
            .unwrap_or_default();

        let action_state = config_actions::state();
        let previous_pressed = action_state.pass_pressed.get();
        let depth = action_state.bind_invocation_depth.get();
        action_state.bind_invocation_depth.set(depth + 1);
        let outermost = depth == 0;
        if outermost {
            action_state.request_bind_release.set(false);
        }
        action_state.pass_pressed.set(i32::from(pressed));
        let _guard = ScopeGuard::new(move || {
            let state = config_actions::state();
            state.pass_pressed.set(previous_pressed);
            state
                .bind_invocation_depth
                .set(state.bind_invocation_depth.get() - 1);
            if outermost {
                state.request_bind_release.set(false);
            }
        });

        let submap_before = self.current_submap();
        let mut result = bind.invoke();
        // HyperWM's event for the embedded shell (`Event::bus()` keybinds `triggered`): a press fired the bind.
        if pressed {
            bus()
                .events
                .keybinds
                .triggered
                .emit(bind.metadata().clone());
        }
        if action_state.request_bind_release.get() {
            result.follow_up = BindFollowUp::TriggerRelease;
        }

        if let Some(key) = &input_key
            && pressed
            && result.follow_up == BindFollowUp::TriggerRelease
        {
            self.input_state.with_mut(|s| {
                if let Some(input) = s.find_mut(key, &input_device)
                    && !holds_bind(&input.release_callbacks, bind)
                {
                    input.release_callbacks.push(bind.downgrade());
                }
            });
        } else if input_key.is_none() && pressed && result.follow_up == BindFollowUp::TriggerRelease
        {
            self.invoke_bind(bind, false, None);
        }

        let reset = &bind.metadata().submap_reset;
        if !reset.is_empty() && submap_before == self.current_submap() {
            let _ = config_actions::set_submap(reset);
        }

        result
    }

    fn invoke_release_callbacks(&self, releases: Vec<PendingRelease>) {
        for release in releases {
            let state = config_actions::state();
            let previous_code = state.last_code.get();
            let previous_mousecode = state.last_mouse_code.get();
            let previous_time = state.time_last_ms.get();
            state.last_code.set(release.action_code);
            state.last_mouse_code.set(release.action_mouse_code);
            state.time_last_ms.set(release.action_time_ms);
            let guard_state = state.clone();
            let _guard = ScopeGuard::new(move || {
                guard_state.last_code.set(previous_code);
                guard_state.last_mouse_code.set(previous_mousecode);
                guard_state.time_last_ms.set(previous_time);
            });
            let pressed_input = self.input_ref(&release.key, &release.device.lock());
            self.invoke_bind(&release.bind, false, pressed_input);
        }
    }

    /// Invokes the deferred binds of a key; `keyboard` is the keyboard of the
    /// event (null by default).
    fn invoke_deferred_binds(
        &self,
        key: &ResolvedKey,
        device: &Sp<dyn IHID>,
        keyboard: &Sp<dyn IKeyboard>,
    ) {
        let key = key.clone();
        let device = device.clone();
        let Some((pressed_at, binds)) = self.input_state.with_mut(|s| {
            s.find_mut(&key, &device).map(|input| {
                let pressed_at = input.action_time_ms;
                (pressed_at, std::mem::take(&mut input.deferred_binds))
            })
        }) else {
            return;
        };

        for weak in binds {
            let bind = weak.lock();
            if !bind.valid() || !self.can_invoke_now(&bind) {
                continue;
            }

            if bind.has_flag(BIND_FLAG_LONG_PRESS) {
                let active_keyboard = if keyboard.valid() {
                    keyboard.clone()
                } else {
                    G_SEAT_MANAGER.pin().keyboard.lock()
                };
                let elapsed = config_actions::state()
                    .time_last_ms
                    .get()
                    .wrapping_sub(pressed_at);
                if !active_keyboard.valid()
                    || elapsed < active_keyboard.keyboard_base().repeat_delay.get().max(0) as u32
                {
                    continue;
                }
            }

            if self.input_ref(&key, &device).is_none() {
                return;
            }

            if bind.chord_size() > 1 {
                let held_keys = self.held_keys();
                let context = BindEventContext {
                    held_keys: &held_keys,
                    trigger: Some(key.clone()),
                    ..BindEventContext::default()
                };
                self.suppress_sub_chords(&bind, &context);
                if self.input_ref(&key, &device).is_none() {
                    return;
                }
            }

            let input = self.input_ref(&key, &device);
            self.invoke_bind(&bind, true, input);
        }
    }

    fn suppress_sub_chords(&self, completed: &PBind, context: &BindEventContext) {
        let mut suppressed: Vec<PBind> = Vec::new();
        for bind in self.registry.binds() {
            if bind == *completed || !bind.is_sub_chord_of(completed, context) {
                continue;
            }

            suppressed.push(bind);
        }

        self.input_state.with_mut(|state| {
            for input in state.pressed_mut() {
                if !completed.contains_key(&input.key) {
                    continue;
                }

                for bind in &suppressed {
                    if !bind.contains_key(&input.key) {
                        continue;
                    }

                    hyperwm_utils::memory::erase_if(&mut input.deferred_binds, |weak| {
                        !weak.valid() || weak.lock() == *bind
                    });
                    if !holds_bind(&input.suppressed_binds, bind) {
                        input.suppressed_binds.push(bind.downgrade());
                    }
                }
            }
        });
    }

    /// Whether suppressed.
    fn is_suppressed(&self, input: &PressedInput, bind: &PBind) -> bool {
        holds_bind(&input.suppressed_binds, bind)
    }

    fn cancel_timed_binds(&self) {
        self.repeat_generation.set(self.repeat_generation.get() + 1);
        self.long_press.with_mut(|b| b.clear());
        self.repeat.with_mut(|b| b.clear());
        if self.long_press_timer.valid() && G_EVENT_LOOP_MANAGER.valid() {
            self.long_press_timer.update_timeout(None);
        }
        if self.repeat_timer.valid() && G_EVENT_LOOP_MANAGER.valid() {
            self.repeat_timer.update_timeout(None);
        }
    }

    fn schedule_long_press(
        &self,
        binds: &[PBind],
        context: &BindEventContext,
        keyboard: &Sp<dyn IKeyboard>,
        requires_held_input: bool,
    ) {
        let active_keyboard = if keyboard.valid() {
            keyboard.clone()
        } else {
            G_SEAT_MANAGER.pin().keyboard.lock()
        };
        let Some(trigger) = &context.trigger else {
            return;
        };
        if !self.timers_registered.get() || !active_keyboard.valid() {
            return;
        }

        let delay = active_keyboard.keyboard_base().repeat_delay.get();
        self.long_press.with_mut(|b| {
            b.clear();
            for bind in binds {
                b.binds.push(bind.downgrade());
            }
            b.trigger = trigger.clone();
            b.device = context.device.downgrade();
            b.keyboard = active_keyboard.downgrade();
            b.has_device = context.device.valid();
            b.requires_held_input = requires_held_input;
        });
        self.long_press_timer
            .update_timeout(Some(Duration::from_millis(delay.max(0) as u64)));
    }

    fn schedule_repeat(
        &self,
        binds: &[PBind],
        context: &BindEventContext,
        keyboard: &Sp<dyn IKeyboard>,
        requires_held_input: bool,
    ) {
        let active_keyboard = if keyboard.valid() {
            keyboard.clone()
        } else {
            G_SEAT_MANAGER.pin().keyboard.lock()
        };
        let Some(trigger) = &context.trigger else {
            return;
        };
        if !self.timers_registered.get()
            || !active_keyboard.valid()
            || active_keyboard.keyboard_base().repeat_rate.get() <= 0
        {
            return;
        }

        let (rate, delay) = {
            let base = active_keyboard.keyboard_base();
            (base.repeat_rate.get(), base.repeat_delay.get())
        };
        self.repeat.with_mut(|b| {
            b.clear();
            for bind in binds {
                b.binds.push(bind.downgrade());
            }
            b.trigger = trigger.clone();
            b.device = context.device.downgrade();
            b.keyboard = active_keyboard.downgrade();
            b.has_device = context.device.valid();
            b.requires_held_input = requires_held_input;
        });
        self.repeat_rate.set(rate as u32);
        self.repeat_generation.set(self.repeat_generation.get() + 1);
        self.repeat_timer
            .update_timeout(Some(Duration::from_millis(delay.max(0) as u64)));
    }

    /// Rebuilds the set of binds that the pressed inputs shadow, leaving out
    /// the input `excluded` of `excluded_device` (none by default).
    pub fn shadow_binds(&self, excluded: Option<&ResolvedKey>, excluded_device: &Sp<dyn IHID>) {
        self.shadowed.with_mut(|s| s.clear());
        if !G_INPUT_MANAGER.valid() {
            return;
        }

        let modifiers = G_INPUT_MANAGER.pin().get_mods_from_all_kbs();

        let mut shadowed: HashSet<Wp<Bind>> = HashSet::new();
        let pressed: Vec<PressedInput> = self.input_state.with(|s| s.pressed().to_vec());
        let held_keys = self.held_keys();

        for bind in self.registry.binds() {
            if !bind.enabled() || bind.has_flag(BIND_FLAG_TRANSPARENT) {
                continue;
            }
            if pressed
                .iter()
                .any(|input| holds_bind(&input.deferred_binds, &bind))
            {
                continue;
            }

            // Multi-key release binds retain their armed state as earlier chord keys are released.
            // Their overlap suppression is tracked on the armed input instead of through the shadowed list.
            let match_release = bind.has_flag(BIND_FLAG_RELEASE) && bind.chord_size() <= 1;

            for input in &pressed {
                if input.key.event.is_some() {
                    continue;
                }

                let device = input.device.lock();
                if !device.valid() {
                    continue;
                }

                if let Some(excluded) = excluded
                    && device == *excluded_device
                    && input.key.code == excluded.code
                    && input.key.event == excluded.event
                {
                    continue;
                }

                let context = BindEventContext {
                    held_keys: &held_keys,
                    trigger: Some(input.key.clone()),
                    modifiers_now: modifiers,
                    modifiers_at_press: input.modifiers_at_press,
                    pressed: !match_release,
                    device,
                    submap: input.submap_at_press.clone(),
                };

                if bind.matches(&context) == BindMatch::Full {
                    shadowed.insert(bind.downgrade());
                    break;
                }
            }
        }

        self.shadowed.set(shadowed);
    }

    pub fn find_conflicting_bind(&self, keysym: Keysym, modifiers: ModifierMask) -> PBind {
        let state = self.xkb_translation_state.get();
        self.registry
            .find_shortcut_conflict(keysym, modifiers, state.as_deref())
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn input_state(&self) -> &Mut<InputState> {
        &self.input_state
    }

    pub fn current_submap(&self) -> String {
        config_actions::state().current_submap.get()
    }

    pub fn update_xkb_translation_state(&self) {
        self.xkb_translation_state.set(None);

        let option = |v: String| if v == STRVAL_EMPTY { String::new() } else { v };

        let filepath = option(PFILEPATH.with(|p| p.get()));
        let rules_name = option(PRULES.with(|p| p.get()));
        let model = option(PMODEL.with(|p| p.get()));
        let layout = option(PLAYOUT.with(|p| p.get()));
        let variant = option(PVARIANT.with(|p| p.get()));
        let options = option(POPTIONS.with(|p| p.get()));

        let rules = RuleNames {
            rules: Some(rules_name.clone()),
            model: Some(model.clone()),
            layout: Some(layout.clone()),
            variant: Some(variant.clone()),
            options: Some(options.clone()),
        };
        let Some(context) = xkb_context_new(XKB_CONTEXT_NO_FLAGS) else {
            return;
        };
        let file = if filepath.is_empty() {
            None
        } else {
            let current_config_path = config_manager::mgr()
                .map(|m| m.current_config_path())
                .unwrap_or_default();
            std::fs::File::open(absolute_path(&filepath, &current_config_path)).ok()
        };
        let mut keymap = match file {
            Some(mut file) => xkb_keymap_new_from_file(
                &context,
                Some(&mut file),
                XKB_KEYMAP_FORMAT_TEXT_V2,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            ),
            None => xkb_keymap_new_from_names2(
                &context,
                Some(&rules),
                XKB_KEYMAP_FORMAT_TEXT_V2,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            ),
        };

        if keymap.is_none() {
            overlay().pin().queue_create_gradient(
                format!(
                    "[Runtime Error] Invalid keyboard layout passed. ( rules: {rules_name}, model: {model}, variant: {variant}, options: {options}, layout: {layout} )"
                ),
                &colors::error(),
            );
            keymap = xkb_keymap_new_from_names2(
                &context,
                Some(&RuleNames::default()),
                XKB_KEYMAP_FORMAT_TEXT_V2,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
        }

        let Some(keymap) = keymap else {
            return;
        };

        self.xkb_translation_state.set(Some(xkb_state_new(&keymap)));
    }

    fn handle_vt(&self, keysym: Keysym) -> bool {
        if !(XKB_KEY_XF86Switch_VT_1..=XKB_KEY_XF86Switch_VT_12).contains(&keysym) {
            return false;
        }

        let vtnr = keysym - XKB_KEY_XF86Switch_VT_1 + 1;

        let cur = G_COMPOSITOR.pin().get_vt_nr();
        if cur == Some(vtnr) {
            return true;
        }

        let backend = G_COMPOSITOR.pin().backend.get();
        if backend.pin().has_session() {
            backend.pin().session.pin().switch_vt(vtnr);
        }
        true
    }

    fn handle_internal_keybinds(&self, keysym: Keysym) -> bool {
        if self.handle_vt(keysym) {
            return true;
        }

        if G_INPUT_MANAGER.pin().get_click_mode() != ClickBehaviorMode::Kill {
            return false;
        }

        if keysym != XKB_KEY_Escape {
            return false;
        }

        G_INPUT_MANAGER
            .pin()
            .set_click_mode(ClickBehaviorMode::Default);
        true
    }

    fn can_invoke_now(&self, bind: &PBind) -> bool {
        if !bind.enabled()
            || !self.registry.contains(bind)
            || self.shadowed.with(|s| s.contains(&bind.downgrade()))
        {
            return false;
        }
        if input_captured() && !bind.has_flag(BIND_FLAG_ALLOW_INPUT_CAPTURE) {
            return false;
        }
        if G_SESSION_LOCK_MANAGER.pin().is_session_locked() && !bind.has_flag(BIND_FLAG_LOCKED) {
            return false;
        }
        disable_inhibit() || !shortcuts_inhibited() || bind.has_flag(BIND_FLAG_DONT_INHIBIT)
    }

    /// The held keys of the input state, as a copy.
    fn held_keys(&self) -> Vec<ResolvedKey> {
        self.input_state.with(|s| s.held_keys().to_vec())
    }

    /// The input state's pressed input for `key` and `device`, as a handle.
    fn input_ref(&self, key: &ResolvedKey, device: &Sp<dyn IHID>) -> Option<InputRef> {
        self.input_state.with(|s| {
            s.find(key, device).map(|input| InputRef {
                key: input.key.clone(),
                device: input.device.lock(),
            })
        })
    }

    /// Runs `f` on the input `input` stands for, if it is still pressed.
    fn with_input_mut<R>(
        &self,
        input: &InputRef,
        f: impl FnOnce(&mut PressedInput) -> R,
    ) -> Option<R> {
        self.input_state
            .with_mut(|s| s.find_mut(&input.key, &input.device).map(f))
    }
}

global!(static KEYBIND_MANAGER: KeybindManager);

/// The keybind manager: set by the compositor's startup; unset before it.
pub fn mgr() -> &'static Global<KeybindManager> {
    &KEYBIND_MANAGER
}

/// Creates the keybind manager when there is none yet.
pub fn ensure_mgr() -> &'static Global<KeybindManager> {
    if !KEYBIND_MANAGER.valid() {
        KEYBIND_MANAGER.set(hyperwm_utils::memory::make_unique(KeybindManager::new()));
    }
    &KEYBIND_MANAGER
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_utils::memory::make_unique;
    use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::XKB_KEY_a;

    use crate::managers::input::input_manager::InputManager;

    #[test]
    fn modifier_keysyms_map_to_their_modifier() {
        // modifierFromXkb
        for (sym, modifier) in [
            (XKB_KEY_Super_L, MODIFIER_META),
            (XKB_KEY_Super_R, MODIFIER_META),
            (XKB_KEY_Alt_L, MODIFIER_ALT),
            (XKB_KEY_Alt_R, MODIFIER_ALT),
            (XKB_KEY_Control_L, MODIFIER_CTRL),
            (XKB_KEY_Control_R, MODIFIER_CTRL),
            (XKB_KEY_Shift_L, MODIFIER_SHIFT),
            (XKB_KEY_Shift_R, MODIFIER_SHIFT),
            (XKB_KEY_Caps_Lock, MODIFIER_CAPS),
            (XKB_KEY_Num_Lock, MODIFIER_MOD2),
        ] {
            assert_eq!(modifier_from_xkb(sym), Some(modifier), "{sym:#x}");
        }
        assert_eq!(modifier_from_xkb(XKB_KEY_a), None);
        assert_eq!(modifier_from_xkb(XKB_KEY_Escape), None);
    }

    #[test]
    fn escape_ends_the_kill_click_mode_and_nothing_else_is_internal() {
        // handleInternalKeybinds: only Escape in the kill mode, and the VT keys
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        let manager = KeybindManager::new();

        assert!(!manager.handle_internal_keybinds(XKB_KEY_Escape));
        assert!(!manager.handle_internal_keybinds(XKB_KEY_a));

        G_INPUT_MANAGER
            .pin()
            .click_behavior
            .set(ClickBehaviorMode::Kill);
        assert!(!manager.handle_internal_keybinds(XKB_KEY_a));
        assert!(manager.handle_internal_keybinds(XKB_KEY_Escape));

        G_INPUT_MANAGER.reset();
    }

    #[test]
    fn only_the_vt_switch_keys_are_vt_keys() {
        // handleVT answers false for every other key without touching the session
        let manager = KeybindManager::new();
        for sym in [
            XKB_KEY_a,
            XKB_KEY_Escape,
            XKB_KEY_XF86Switch_VT_1 - 1,
            XKB_KEY_XF86Switch_VT_12 + 1,
        ] {
            assert!(!manager.handle_vt(sym), "{sym:#x}");
        }
    }

    #[test]
    fn a_manager_without_the_event_loop_registers_no_timers() {
        // the timers are registered only when the event loop manager exists
        assert!(!G_EVENT_LOOP_MANAGER.valid());
        let manager = KeybindManager::new();
        assert!(!manager.timers_registered.get());
        // timed binds can be cancelled all the same
        manager.cancel_timed_binds();
        assert_eq!(manager.repeat_generation.get(), 1);
    }

    #[test]
    fn a_new_manager_starts_empty() {
        let manager = KeybindManager::new();
        assert!(manager.registry().empty());
        assert!(manager.input_state().borrow().pressed().is_empty());
        assert_eq!(manager.repeat_rate.get(), 50);
    }
}
