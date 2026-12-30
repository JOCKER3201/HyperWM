// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The text input and input popup parameters and results are `Wp<TextInput>` and `Wp<InputMethodPopup>` (the relay owns them in `Up`s).
// The relay is a member of the input manager, so the listeners reach it through `G_INPUT_MANAGER.pin().relay`.
// The keyboard focus listener is a member of the relay (`listeners.keyboard_focus`): a static one would outlive a recreated input manager.
// The constructor's protocols (text input v3, text input v1, input method) are reached with try_pin: the desktop model's tests build an input manager without them; a protocol created later gets its listener from `init_protocol_listeners`.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Sp, Up, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::state::focus_state::focus_state;
use crate::event::event_bus::bus;
use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::input::input_method_popup::InputMethodPopup;
use crate::managers::input::text_input::TextInput;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::input_method_v2::{InputMethodPopupV2, InputMethodV2, PROTO_IME};
use crate::protocols::text_input_v1::{PROTO_TEXT_INPUT_V1, TextInputV1};
use crate::protocols::text_input_v3::{PROTO_TEXT_INPUT_V3, TextInputV3};

/// The listeners of the input method relay.
#[derive(Default)]
pub struct InputMethodRelayListeners {
    pub new_tiv3: ListenerHandle,
    pub new_tiv1: ListenerHandle,
    pub new_ime: ListenerHandle,
    pub commit_ime: ListenerHandle,
    pub destroy_ime: ListenerHandle,
    pub new_popup: ListenerHandle,
    /// The constructor's static keyboard focus listener.
    pub keyboard_focus: ListenerHandle,
}

/// The input method relay.
pub struct InputMethodRelay {
    pub input_method: Mut<Wp<InputMethodV2>>,
    pub(crate) text_inputs: Mut<Vec<Up<TextInput>>>,
    pub(crate) input_method_popups: Mut<Vec<Up<InputMethodPopup>>>,
    pub(crate) last_kb_focus: Mut<Wp<WlSurfaceResource>>,
    pub(crate) listeners: Mut<InputMethodRelayListeners>,
}

impl Default for InputMethodRelay {
    fn default() -> Self {
        InputMethodRelay::new()
    }
}

fn with_relay(f: impl FnOnce(&InputMethodRelay)) {
    if let Some(im) = G_INPUT_MANAGER.try_pin() {
        f(&im.relay);
    }
}

impl InputMethodRelay {
    pub fn new() -> InputMethodRelay {
        let s = InputMethodRelay {
            input_method: Mut::new(Wp::default()),
            text_inputs: Mut::new(Vec::new()),
            input_method_popups: Mut::new(Vec::new()),
            last_kb_focus: Mut::new(Wp::default()),
            listeners: Mut::new(InputMethodRelayListeners::default()),
        };

        s.listeners.borrow_mut().keyboard_focus =
            bus()
                .events
                .input
                .keyboard
                .focus
                .listen(|surf: &Sp<WlSurfaceResource>| {
                    with_relay(|r| r.on_keyboard_focus(surf.clone()))
                });

        s.init_protocol_listeners();
        s
    }

    /// The constructor's listeners on the text input and input method
    /// protocols, for those that exist and have none yet.
    pub fn init_protocol_listeners(&self) {
        if !self.listeners.borrow().new_tiv3.valid()
            && let Some(p) = PROTO_TEXT_INPUT_V3.try_pin()
        {
            let l = p.events.new_text_input.listen(|input: &Wp<TextInputV3>| {
                with_relay(|r| r.on_new_text_input_v3(input.clone()))
            });
            self.listeners.borrow_mut().new_tiv3 = l;
        }
        if !self.listeners.borrow().new_tiv1.valid()
            && let Some(p) = PROTO_TEXT_INPUT_V1.try_pin()
        {
            let l = p.events.new_text_input.listen(|input: &Wp<TextInputV1>| {
                with_relay(|r| r.on_new_text_input_v1(input.clone()))
            });
            self.listeners.borrow_mut().new_tiv1 = l;
        }
        if !self.listeners.borrow().new_ime.valid()
            && let Some(p) = PROTO_IME.try_pin()
        {
            let l = p
                .events
                .new_ime
                .listen(|ime: &Sp<InputMethodV2>| with_relay(|r| r.on_new_ime(ime.clone())));
            self.listeners.borrow_mut().new_ime = l;
        }
    }

    pub fn on_new_ime(&self, p_ime: Sp<InputMethodV2>) {
        if !self.input_method.get().expired() {
            log!(Err, "Cannot register 2 IMEs at once!");

            p_ime.unavailable();

            return;
        }

        self.input_method.set(p_ime.downgrade());

        let commit_ime = p_ime.events.on_commit.listen(|_| {
            with_relay(|r| {
                let pti = r.get_focused_text_input();

                let Some(pti) = pti.try_pin() else {
                    log!(Debug, "No focused TextInput on IME Commit");
                    return;
                };

                pti.update_ime_state(r.input_method.get().lock());
            })
        });

        let destroy_ime = p_ime.events.destroy.listen(|_| {
            with_relay(|r| {
                let pti = r.get_focused_text_input();

                log!(Debug, "IME Destroy");

                if let Some(pti) = pti.try_pin() {
                    pti.leave();
                }

                r.input_method.reset();
            })
        });

        let new_popup = p_ime
            .events
            .new_popup
            .listen(|popup: &Sp<InputMethodPopupV2>| {
                with_relay(|r| {
                    r.input_method_popups
                        .push(InputMethodPopup::create(popup.clone()));
                    log!(Debug, "New input popup");
                })
            });

        {
            let mut l = self.listeners.borrow_mut();
            l.commit_ime = commit_ime;
            l.destroy_ime = destroy_ime;
            l.new_popup = new_popup;
        }

        let focused = focus_state().surface();
        if !focused.valid() {
            return;
        }

        for ti in self.text_input_snapshot() {
            let Some(ti) = ti.try_pin() else { continue };
            if ti.client() != focused.client() {
                continue;
            }

            if ti.is_v3() {
                ti.enter(focus_state().surface());
            } else {
                ti.on_enabled(focus_state().surface());
            }
        }
    }

    fn text_input_snapshot(&self) -> Vec<Wp<TextInput>> {
        self.text_inputs
            .with(|v| v.iter().map(|ti| ti.downgrade()).collect())
    }

    pub fn remove_popup(&self, popup: Wp<InputMethodPopup>) {
        self.input_method_popups.erase_if(|other| *other == popup);
    }

    /// The focused text input.
    pub fn get_focused_text_input(&self) -> Wp<TextInput> {
        let focused = focus_state().surface();
        if !focused.valid() {
            return Wp::default();
        }

        let inputs = self.text_input_snapshot();
        for ti in &inputs {
            let Some(p) = ti.try_pin() else { continue };
            if p.focused_surface() == focused && p.is_enabled() {
                return ti.clone();
            }
        }

        for ti in &inputs {
            let Some(p) = ti.try_pin() else { continue };
            if p.focused_surface() == focused {
                return ti.clone();
            }
        }

        Wp::default()
    }

    pub fn on_new_text_input_v3(&self, tiv3: Wp<TextInputV3>) {
        self.text_inputs.push(TextInput::create_v3(tiv3));
    }

    pub fn on_new_text_input_v1(&self, tiv1: Wp<TextInputV1>) {
        self.text_inputs.push(TextInput::create_v1(tiv1));
    }

    pub fn remove_text_input(&self, input: Wp<TextInput>) {
        self.text_inputs.erase_if(|other| *other == input);
    }

    pub fn update_all_popups(&self) {
        let popups: Vec<Wp<InputMethodPopup>> = self
            .input_method_popups
            .with(|v| v.iter().map(|p| p.downgrade()).collect());
        for p in popups {
            if let Some(p) = p.try_pin() {
                p.on_commit();
            }
        }
    }

    /// Activates the input method for `input`, committing its state if `should_commit`.
    pub fn activate_ime(&self, input: Wp<TextInput>, should_commit: bool) {
        if self.input_method.get().expired() {
            return;
        }

        self.input_method.get().pin().activate();
        if should_commit {
            self.commit_ime_state(input);
        }
    }

    /// Deactivates the input method for `input`, committing its state if `should_commit`.
    pub fn deactivate_ime(&self, input: Wp<TextInput>, should_commit: bool) {
        if self.input_method.get().expired() {
            return;
        }

        self.input_method.get().pin().deactivate();
        if should_commit {
            self.commit_ime_state(input);
        }
    }

    pub fn commit_ime_state(&self, input: Wp<TextInput>) {
        if self.input_method.get().expired() {
            return;
        }

        input
            .pin()
            .commit_state_to_ime(self.input_method.get().lock());
    }

    pub fn on_keyboard_focus(&self, p_surface: Sp<WlSurfaceResource>) {
        // HyperWM: an embedded shell takes text input as an input method
        // would, so the text inputs follow the keyboard focus also without an
        // input-method-v2 client while a shell is embedded.
        if self.input_method.get().expired()
            && !crate::embed::text_input::shell_follows_text_input()
        {
            return;
        }

        if p_surface == self.last_kb_focus.get() {
            return;
        }

        self.last_kb_focus.set(p_surface.downgrade());

        for ti in self.text_input_snapshot() {
            let Some(ti) = ti.try_pin() else { continue };
            if !ti.focused_surface().valid() {
                continue;
            }

            ti.leave();
        }

        if !p_surface.valid() {
            return;
        }

        for ti in self.text_input_snapshot() {
            let Some(ti) = ti.try_pin() else { continue };
            if !ti.is_v3() {
                continue;
            }

            if ti.client() != p_surface.client() {
                continue;
            }

            ti.enter(p_surface.clone());
        }
    }

    pub fn popup_from_coords(&self, point: Vector2D) -> Wp<InputMethodPopup> {
        let popups: Vec<Wp<InputMethodPopup>> = self
            .input_method_popups
            .with(|v| v.iter().map(|p| p.downgrade()).collect());
        for p in popups {
            let Some(pp) = p.try_pin() else { continue };
            if pp.should_be_rendered() && pp.is_vec_in_popup(point) {
                return p;
            }
        }

        Wp::default()
    }

    pub fn popup_from_surface(&self, surface: Sp<WlSurfaceResource>) -> Wp<InputMethodPopup> {
        let popups: Vec<Wp<InputMethodPopup>> = self
            .input_method_popups
            .with(|v| v.iter().map(|p| p.downgrade()).collect());
        for p in popups {
            let Some(pp) = p.try_pin() else { continue };
            if pp.get_surface() == surface {
                return p;
            }
        }

        Wp::default()
    }

    /// The text inputs (for the embedded shell and tests).
    pub fn text_inputs(&self) -> Vec<Wp<TextInput>> {
        self.text_input_snapshot()
    }

    /// The input method popups (for the renderer and tests).
    pub fn popups(&self) -> Vec<Wp<InputMethodPopup>> {
        self.input_method_popups
            .with(|v| v.iter().map(|p| p.downgrade()).collect())
    }
}
