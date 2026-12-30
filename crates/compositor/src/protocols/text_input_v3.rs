// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `TextInputV3` is built with `make_shared_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_TEXT_INPUT_V3`.
// - Any enable on an enabled text input is a reset (the commit handler's condition below); a pending disable is not required for it.
// - The text-input-v3 XML vendored by hyperwm-protocols is newer than the requests this implementation handles: the requests it has no handler for (set_available_actions, show_input_panel, hide_input_panel) stay without one, as the generated code ignores unknown requests.

use hyperwm_protocols::text_input_unstable_v3 as text_input;
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::SignalT;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signals emitted by the text input v3.
#[derive(Default)]
pub struct TextInputV3Events {
    pub on_commit: SignalT<()>,
    pub enable: SignalT<()>,
    pub disable: SignalT<()>,
    pub reset: SignalT<()>,
    pub destroy: SignalT<()>,
}

/// The text input v3 surrounding.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextInputV3Surrounding {
    pub updated: bool,
    pub text: String,
    pub cursor: u32,
    pub anchor: u32,
}

/// The text input v3 content type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextInputV3ContentType {
    pub updated: bool,
    pub hint: text_input::ZwpTextInputV3ContentHint,
    pub purpose: text_input::ZwpTextInputV3ContentPurpose,
}

impl Default for TextInputV3ContentType {
    fn default() -> Self {
        TextInputV3ContentType {
            updated: false,
            hint: text_input::ZwpTextInputV3ContentHint::NONE,
            purpose: text_input::ZwpTextInputV3ContentPurpose::NORMAL,
        }
    }
}

/// The text input v3 box.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TextInputV3Box {
    pub updated: bool,
    pub cursor_box: CBox,
}

/// The text input v3 enabled.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextInputV3Enabled {
    pub is_enable_pending: bool,
    pub is_disable_pending: bool,
    pub value: bool,
}

/// The text input v3 state.
#[derive(Clone, Debug, PartialEq)]
pub struct TextInputV3State {
    pub surrounding: TextInputV3Surrounding,
    pub content_type: TextInputV3ContentType,
    pub box_: TextInputV3Box,
    pub enabled: TextInputV3Enabled,
    pub cause: text_input::ZwpTextInputV3ChangeCause,
}

impl Default for TextInputV3State {
    fn default() -> Self {
        TextInputV3State {
            surrounding: TextInputV3Surrounding::default(),
            content_type: TextInputV3ContentType::default(),
            box_: TextInputV3Box::default(),
            enabled: TextInputV3Enabled::default(),
            cause: text_input::ZwpTextInputV3ChangeCause::INPUT_METHOD,
        }
    }
}

impl TextInputV3State {
    /// Resets the object state.
    pub fn reset(&mut self) {
        self.cause = text_input::ZwpTextInputV3ChangeCause::INPUT_METHOD;
        self.surrounding.updated = false;
        self.content_type.updated = false;
        self.box_.updated = false;
    }
}

/// The text input v3.
pub struct TextInputV3 {
    /// The signals this object emits.
    pub events: TextInputV3Events,
    /// The pending.
    pub pending: Mut<TextInputV3State>,
    /// The current.
    pub current: Mut<TextInputV3State>,
    /// The generated protocol resource.
    resource: Sp<text_input::ZwpTextInputV3>,
    /// The serial.
    serial: Mut<i32>,
}

impl Object for TextInputV3 {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(TextInputV3);

impl TextInputV3 {
    /// Creates a new instance.
    pub fn new(this: &Wp<TextInputV3>, resource: Sp<text_input::ZwpTextInputV3>) -> TextInputV3 {
        let s = TextInputV3 {
            events: TextInputV3Events::default(),
            pending: Mut::new(TextInputV3State::default()),
            current: Mut::new(TextInputV3State::default()),
            resource,
            serial: Mut::new(0),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        crate::log!(Debug, "New tiv3 at {:016x}", this.addr());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TEXT_INPUT_V3.pin().destroy_text_input(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_TEXT_INPUT_V3.pin().destroy_text_input(&this);
            }
        });

        let t = this.clone();
        s.resource.set_commit(move |_r| {
            let this = t.pin();
            let was_enabled = this.current.borrow().enabled.value;

            let pending = this.pending.get();
            this.current.set(pending);
            this.serial.set(this.serial.get().wrapping_add(1));

            let enabled = this.current.borrow().enabled;
            if was_enabled && !enabled.value {
                this.events.disable.emit(());
            } else if !was_enabled && enabled.value {
                this.events.enable.emit(());
            } else if enabled.value && enabled.is_enable_pending {
                // An enable on an enabled text input is a reset whether or not a disable is pending.
                this.events.reset.emit(());
            } else {
                this.events.on_commit.emit(());
            }

            let mut p = this.pending.borrow_mut(); // leaf
            p.enabled.is_enable_pending = false;
            p.enabled.is_disable_pending = false;
        });

        let t = this.clone();
        s.resource
            .set_set_surrounding_text(move |_r, text, cursor, anchor| {
                let this = t.pin();
                let mut p = this.pending.borrow_mut(); // leaf
                p.surrounding.updated = true;
                p.surrounding.anchor = anchor as u32;
                p.surrounding.cursor = cursor as u32;
                p.surrounding.text = text.to_owned();
            });

        let t = this.clone();
        s.resource.set_set_text_change_cause(move |_r, cause| {
            t.pin().pending.borrow_mut().cause = cause;
        });

        let t = this.clone();
        s.resource.set_set_content_type(move |_r, hint, purpose| {
            let this = t.pin();
            let mut p = this.pending.borrow_mut(); // leaf
            p.content_type.updated = true;
            p.content_type.hint = hint;
            p.content_type.purpose = purpose;
        });

        let t = this.clone();
        s.resource.set_set_cursor_rectangle(move |_r, x, y, w, h| {
            let this = t.pin();
            let mut p = this.pending.borrow_mut(); // leaf
            p.box_.updated = true;
            p.box_.cursor_box = CBox::new(x as f64, y as f64, w as f64, h as f64);
        });

        let t = this.clone();
        s.resource.set_enable(move |_r| {
            let this = t.pin();
            let mut p = this.pending.borrow_mut(); // leaf
            p.reset();
            p.enabled.value = true;
            p.enabled.is_enable_pending = true;
        });

        let t = this.clone();
        s.resource.set_disable(move |_r| {
            let this = t.pin();
            let mut p = this.pending.borrow_mut(); // leaf
            p.enabled.value = false;
            p.enabled.is_disable_pending = true;
        });

        s
    }

    /// Handles enter.
    pub fn enter(&self, surf: Sp<WlSurfaceResource>) {
        self.resource.send_enter(&surf.get_resource());
    }

    /// Handles leave.
    pub fn leave(&self, surf: Sp<WlSurfaceResource>) {
        self.resource.send_leave(&surf.get_resource());
    }

    /// Handles preedit string.
    pub fn preedit_string(&self, text: &str, cursor_begin: i32, cursor_end: i32) {
        self.resource
            .send_preedit_string(Some(text), cursor_begin, cursor_end);
    }

    /// Commits the string.
    pub fn commit_string(&self, text: &str) {
        self.resource.send_commit_string(Some(text));
    }

    /// Handles delete surrounding text.
    pub fn delete_surrounding_text(&self, before_length: u32, after_length: u32) {
        self.resource
            .send_delete_surrounding_text(before_length, after_length);
    }

    /// Sends the done event.
    pub fn send_done(&self) {
        self.resource.send_done(self.serial.get() as u32);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// The client that owns the resource.
    pub fn client(&self) -> Option<Client> {
        self.resource.resource().and_then(|r| r.client())
    }
}

/// The signals emitted by the text input v3 protocol.
#[derive(Default)]
pub struct TextInputV3ProtocolEvents {
    pub new_text_input: SignalT<Wp<TextInputV3>>,
}

/// The text input v3 protocol: its global and bound objects.
pub struct TextInputV3Protocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: TextInputV3ProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<text_input::ZwpTextInputManagerV3>>>,
    /// The text inputs.
    text_inputs: Mut<Vec<Sp<TextInputV3>>>,
}

impl Object for TextInputV3Protocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(TextInputV3Protocol: dyn IWaylandProtocol);

impl TextInputV3Protocol {
    /// Creates the text input v3 protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<TextInputV3Protocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> TextInputV3Protocol {
        TextInputV3Protocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: TextInputV3ProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            text_inputs: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &text_input::ZwpTextInputManagerV3) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the text input.
    fn destroy_text_input(&self, input: &TextInputV3) {
        self.text_inputs.erase_if(|other| other.points_to(input));
    }

    /// Handles get text input.
    fn on_get_text_input(
        &self,
        p_mgr: &text_input::ZwpTextInputManagerV3,
        id: u32,
        _seat: &Resource,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            TextInputV3::new(
                this,
                text_input::ZwpTextInputV3::new(&client, p_mgr.version(), id),
            )
        });
        self.text_inputs.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.text_inputs.pop();
            drop(popped);
            crate::log!(Err, "Failed to create a tiv3 resource");
            return;
        }

        self.events.new_text_input.emit(resource.downgrade());
    }
}

impl IWaylandProtocol for TextInputV3Protocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = text_input::ZwpTextInputManagerV3::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_TEXT_INPUT_V3.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_TEXT_INPUT_V3.pin().on_manager_resource_destroy(p_mgr));
        resource.set_get_text_input(|p_mgr, id, seat| {
            PROTO_TEXT_INPUT_V3.pin().on_get_text_input(p_mgr, id, seat)
        });
    }
}

global!(
    /// The process-wide `TextInputV3Protocol` instance.
    pub static PROTO_TEXT_INPUT_V3: TextInputV3Protocol
);
