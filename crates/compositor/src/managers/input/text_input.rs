// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The constructors' callbacks capture `this`: `create_v3`/`create_v1` build the object, set `self_` and then run them (the constructor body needs a shared this).
// The client is an `Option<Client>`; the `this` the relay receives is `self.self_` (a `Wp<TextInput>`).
// The relay is `G_INPUT_MANAGER.pin().relay` (a member of the input manager).
// The text input v3 protocol (unit protocols-input) emits `reset` on an enable of an enabled text input, which `on_reset` answers by deactivating and activating the input method with the text input's state.

use hyperwm_protocols::{text_input_unstable_v1, text_input_unstable_v3};
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::Client;

use crate::desktop::state::focus_state::focus_state;
use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::input_method_v2::InputMethodV2;
use crate::protocols::text_input_v1::TextInputV1;
use crate::protocols::text_input_v3::TextInputV3;

/// The listeners of the text input.
#[derive(Default)]
struct TextInputListeners {
    enable: ListenerHandle,
    disable: ListenerHandle,
    reset: ListenerHandle,
    commit: ListenerHandle,
    destroy: ListenerHandle,
    surface_unmap: ListenerHandle,
    surface_destroy: ListenerHandle,
}

/// The text input.
pub struct TextInput {
    focused_surface: Mut<Wp<WlSurfaceResource>>,
    enter_locks: Mut<i32>,
    v3_input: Wp<TextInputV3>,
    v1_input: Wp<TextInputV1>,
    listeners: Mut<TextInputListeners>,
    self_: Mut<Wp<TextInput>>,
}

impl Object for TextInput {}
hyperwm_utils::impl_castable!(TextInput);

impl TextInput {
    fn new(v3: Wp<TextInputV3>, v1: Wp<TextInputV1>) -> TextInput {
        TextInput {
            focused_surface: Mut::new(Wp::default()),
            enter_locks: Mut::new(0),
            v3_input: v3,
            v1_input: v1,
            listeners: Mut::new(TextInputListeners::default()),
            self_: Mut::new(Wp::default()),
        }
    }

    pub fn create_v3(ti: Wp<TextInputV3>) -> Up<TextInput> {
        let s = make_unique(TextInput::new(ti, Wp::default()));
        s.self_.set(s.downgrade());
        // the constructor body needs a shared this.
        s.init_callbacks();
        s
    }

    pub fn create_v1(ti: Wp<TextInputV1>) -> Up<TextInput> {
        let s = make_unique(TextInput::new(Wp::default(), ti));
        s.self_.set(s.downgrade());
        // the constructor body needs a shared this.
        s.init_callbacks();
        s
    }

    fn init_callbacks(&self) {
        let this = self.self_.get();
        if self.is_v3() {
            let input = self.v3_input.lock();

            let enable = input.events.enable.listen({
                let this = this.clone();
                move |_| this.pin().on_enabled(Sp::null())
            });
            let disable = input.events.disable.listen({
                let this = this.clone();
                move |_| this.pin().on_disabled()
            });
            let commit = input.events.on_commit.listen({
                let this = this.clone();
                move |_| this.pin().on_commit()
            });
            let reset = input.events.reset.listen({
                let this = this.clone();
                move |_| this.pin().on_reset()
            });
            let destroy = input.events.destroy.listen({
                let this = this.clone();
                move |_| this.pin().destroy()
            });
            {
                let mut l = self.listeners.borrow_mut();
                l.enable = enable;
                l.disable = disable;
                l.commit = commit;
                l.reset = reset;
                l.destroy = destroy;
            }

            let focused = focus_state().surface();
            if focused.valid() && focused.client() == input.client() {
                self.enter(focused);
            }
        } else {
            let input = self.v1_input.lock();

            let enable = input.events.enable.listen({
                let this = this.clone();
                move |surface: &Sp<WlSurfaceResource>| this.pin().on_enabled(surface.clone())
            });
            let disable = input.events.disable.listen({
                let this = this.clone();
                move |_| this.pin().on_disabled()
            });
            let commit = input.events.on_commit.listen({
                let this = this.clone();
                move |_| this.pin().on_commit()
            });
            let reset = input.events.reset.listen({
                let this = this.clone();
                move |_| this.pin().on_reset()
            });
            let destroy = input.events.destroy.listen({
                let this = this.clone();
                move |_| this.pin().destroy()
            });
            let mut l = self.listeners.borrow_mut();
            l.enable = enable;
            l.disable = disable;
            l.commit = commit;
            l.reset = reset;
            l.destroy = destroy;
        }
    }

    fn destroy(&self) {
        self.reset_surface_listeners();

        let im = G_INPUT_MANAGER.pin();
        im.relay.remove_text_input(self.self_.get());

        if !im.relay.get_focused_text_input().valid() {
            im.relay.deactivate_ime(Wp::default(), false);
        }
    }

    fn reset_surface_listeners(&self) {
        let (unmap, destroy) = {
            let mut l = self.listeners.borrow_mut();
            (
                std::mem::take(&mut l.surface_unmap),
                std::mem::take(&mut l.surface_destroy),
            )
        };
        drop(unmap);
        drop(destroy);
    }

    pub fn on_enabled(&self, surf_v1: Sp<WlSurfaceResource>) {
        log!(Debug, "TI ENABLE");

        let im = G_INPUT_MANAGER.pin();
        let has_ime = !im.relay.input_method.get().expired();
        // HyperWM: without an input method, an embedded shell still takes the
        // text input (the relay's keyboard focus rule).
        if !has_ime && !crate::embed::text_input::shell_follows_text_input() {
            // LOG(Log::WARN,  "Enabling TextInput on no IME!");
            return;
        }

        // v1 only, map surface to PTI
        if !self.is_v3() {
            if focus_state().surface() != surf_v1 || !self.v1_input.pin().active.get() {
                return;
            }

            self.enter(surf_v1);
        }

        if has_ime {
            im.relay.activate_ime(self.self_.get(), true);
        }
    }

    pub fn on_disabled(&self) {
        let im = G_INPUT_MANAGER.pin();
        let has_ime = !im.relay.input_method.get().expired();
        if !has_ime && !crate::embed::text_input::shell_follows_text_input() {
            //  LOG(Log::WARN,  "Disabling TextInput on no IME!");
            return;
        }

        if !self.is_v3() {
            self.leave();
        }

        self.reset_surface_listeners();

        if !has_ime {
            return;
        }

        if !self.focused_surface().valid() {
            return;
        }

        let pfocusedti = im.relay.get_focused_text_input();
        if !pfocusedti.valid() || pfocusedti != self.self_.get() {
            return;
        }

        im.relay.deactivate_ime(self.self_.get(), true);
    }

    pub fn on_reset(&self) {
        let im = G_INPUT_MANAGER.pin();
        if im.relay.input_method.get().expired() {
            return;
        }

        if !self.focused_surface().valid() {
            return;
        }

        let pfocusedti = im.relay.get_focused_text_input();
        if !pfocusedti.valid() || pfocusedti != self.self_.get() {
            return;
        }

        im.relay.deactivate_ime(self.self_.get(), false);
        im.relay.activate_ime(self.self_.get(), true);
    }

    pub fn on_commit(&self) {
        let im = G_INPUT_MANAGER.pin();
        if im.relay.input_method.get().expired() {
            //   LOG(Log::WARN,  "Committing TextInput on no IME!");
            return;
        }

        let enabled = if self.is_v3() {
            self.v3_input.pin().current.borrow().enabled.value
        } else {
            self.v1_input.pin().active.get()
        };
        if !enabled {
            log!(Warn, "Disabled TextInput commit?");
            return;
        }

        im.relay.commit_ime_state(self.self_.get());
    }

    fn set_focused_surface(&self, p_surface: Sp<WlSurfaceResource>) {
        if p_surface == self.focused_surface.get() {
            return;
        }

        self.focused_surface.set(p_surface.downgrade());

        if !p_surface.valid() {
            return;
        }

        self.reset_surface_listeners();

        let this = self.self_.get();
        let on_gone = |what: &'static str| {
            let this = this.clone();
            move |_: &()| {
                let this = this.pin();
                log!(Debug, "{}", what);

                if this.enter_locks.get() != 0 {
                    this.enter_locks.set(this.enter_locks.get() - 1);
                }
                this.focused_surface.reset();
                this.reset_surface_listeners();

                if this.is_v3()
                    && !this.v3_input.expired()
                    && this.v3_input.pin().current.borrow().enabled.value
                {
                    let v3 = this.v3_input.pin();
                    {
                        let mut pending = v3.pending.borrow_mut();
                        pending.enabled.value = false;
                        pending.enabled.is_disable_pending = false;
                        pending.enabled.is_enable_pending = false;
                    }
                    v3.current.borrow_mut().enabled.value = false;
                }

                let im = G_INPUT_MANAGER.pin();
                if !im.relay.get_focused_text_input().valid() {
                    im.relay.deactivate_ime(this.self_.get(), true);
                }
            }
        };

        let unmap = p_surface.events.unmap.listen(on_gone("Unmap TI owner1"));
        let destroy = p_surface
            .events
            .destroy
            .listen(on_gone("Destroy TI owner1"));
        let mut l = self.listeners.borrow_mut();
        l.surface_unmap = unmap;
        l.surface_destroy = destroy;
    }

    pub fn is_v3(&self) -> bool {
        self.v3_input.valid() && !self.v1_input.valid()
    }

    pub fn enter(&self, p_surface: Sp<WlSurfaceResource>) {
        if !p_surface.valid() || !p_surface.mapped.get() {
            return;
        }

        if p_surface == self.focused_surface() {
            return;
        }

        if self.focused_surface().valid() {
            self.leave();
        }

        self.enter_locks.set(self.enter_locks.get() + 1);
        if self.enter_locks.get() != 1 {
            log!(Err, "BUG THIS: TextInput has != 1 locks in enter");
            self.leave();
            self.enter_locks.set(1);
        }

        if self.is_v3() {
            self.v3_input.pin().enter(p_surface.clone());
        } else {
            self.v1_input.pin().enter(p_surface.clone());
        }

        self.set_focused_surface(p_surface);
    }

    pub fn leave(&self) {
        if !self.focused_surface().valid() {
            return;
        }

        self.enter_locks.set(self.enter_locks.get() - 1);
        if self.enter_locks.get() != 0 {
            log!(Err, "BUG THIS: TextInput has != 0 locks in leave");
            self.enter_locks.set(0);
        }

        if self.is_v3() {
            self.v3_input.pin().leave(self.focused_surface());
        } else {
            self.v1_input.pin().leave();
        }

        self.set_focused_surface(Sp::null());

        G_INPUT_MANAGER
            .pin()
            .relay
            .deactivate_ime(self.self_.get(), true);
    }

    pub fn focused_surface(&self) -> Sp<WlSurfaceResource> {
        self.focused_surface.lock()
    }

    pub fn client(&self) -> Option<Client> {
        if self.is_v3() {
            self.v3_input.pin().client()
        } else {
            self.v1_input.pin().client()
        }
    }

    pub fn commit_state_to_ime(&self, ime: Sp<InputMethodV2>) {
        if self.is_v3() && !self.v3_input.expired() {
            let input = self.v3_input.lock();
            let current = input.current.get();

            if current.surrounding.updated {
                ime.surrounding_text(
                    &current.surrounding.text,
                    current.surrounding.cursor,
                    current.surrounding.anchor,
                );
            }

            ime.text_change_cause(current.cause);

            if current.content_type.updated {
                ime.text_content_type(current.content_type.hint, current.content_type.purpose);
            }
        } else if !self.v1_input.expired() {
            let input = self.v1_input.lock();

            let surrounding = input.pending_surrounding.get();
            if surrounding.is_pending {
                ime.surrounding_text(&surrounding.text, surrounding.cursor, surrounding.anchor);
            }

            ime.text_change_cause(text_input_unstable_v3::ZwpTextInputV3ChangeCause::INPUT_METHOD);

            let content_type = input.pending_content_type.get();
            if content_type.is_pending {
                ime.text_content_type(
                    text_input_unstable_v3::ZwpTextInputV3ContentHint(content_type.hint),
                    text_input_unstable_v3::ZwpTextInputV3ContentPurpose(content_type.purpose),
                );
            }
        }

        G_INPUT_MANAGER.pin().relay.update_all_popups();

        ime.done();
    }

    pub fn update_ime_state(&self, ime: Sp<InputMethodV2>) {
        let current = ime.current.get();
        if self.is_v3() {
            let input = self.v3_input.lock();

            if current.preedit_string.committed {
                input.preedit_string(
                    &current.preedit_string.string,
                    current.preedit_string.begin,
                    current.preedit_string.end,
                );
            }

            if current.committed_string.committed {
                input.commit_string(&current.committed_string.string);
            }

            if current.delete_surrounding.committed {
                input.delete_surrounding_text(
                    current.delete_surrounding.before,
                    current.delete_surrounding.after,
                );
            }

            input.send_done();
        } else {
            let input = self.v1_input.lock();
            let serial = input.serial.get();

            if current.preedit_string.committed {
                input.preedit_cursor(current.preedit_string.begin);
                input.preedit_styling(
                    0,
                    current.preedit_string.string.len() as u32,
                    text_input_unstable_v1::ZwpTextInputV1PreeditStyle::HIGHLIGHT,
                );
                input.preedit_string(serial, &current.preedit_string.string, "");
            } else {
                input.preedit_cursor(0);
                input.preedit_styling(
                    0,
                    0,
                    text_input_unstable_v1::ZwpTextInputV1PreeditStyle::HIGHLIGHT,
                );
                input.preedit_string(serial, "", "");
            }

            if current.committed_string.committed {
                input.commit_string(serial, &current.committed_string.string);
            }

            if current.delete_surrounding.committed {
                // the usize subtraction wraps before the narrowing to i32.
                input.delete_surrounding_text(
                    (current.preedit_string.string.len() as u64)
                        .wrapping_sub(u64::from(current.delete_surrounding.before))
                        as i32,
                    current
                        .delete_surrounding
                        .after
                        .wrapping_add(current.delete_surrounding.before),
                );

                if current.preedit_string.committed {
                    input.commit_string(serial, &current.preedit_string.string);
                }
            }
        }
    }

    pub fn has_cursor_rectangle(&self) -> bool {
        !self.is_v3() || self.v3_input.pin().current.borrow().box_.updated
    }

    pub fn cursor_box(&self) -> CBox {
        if self.is_v3() {
            self.v3_input.pin().current.borrow().box_.cursor_box
        } else {
            self.v1_input.pin().cursor_rectangle.get()
        }
    }

    pub fn is_enabled(&self) -> bool {
        if self.is_v3() {
            self.v3_input.pin().current.borrow().enabled.value
        } else {
            true
        }
    }

    /// The v3 text input (for the embedded shell's text input state).
    pub fn v3_input(&self) -> Wp<TextInputV3> {
        self.v3_input.clone()
    }

    /// The v1 text input (for the embedded shell's text input state).
    pub fn v1_input(&self) -> Wp<TextInputV1> {
        self.v1_input.clone()
    }
}
