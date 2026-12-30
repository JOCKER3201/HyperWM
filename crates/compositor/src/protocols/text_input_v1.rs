// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The members the text input manager reads are `pub(crate)`.
// - `TextInputV1` is built with `make_shared_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_TEXT_INPUT_V1`.
// - `destroy_resource_text_input` and `destroy_resource_manager` remove one kind of resource each.
// - The `activate` request's surface is a non-nullable object, so the core rejects a null one before the handler; the null check stays as a check of the surface lookup.
// - The texts of the events are `&str`.

use hyperwm_protocols::text_input_unstable_v1 as text_input;
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::SignalT;
use hyperwm_wayland_server::{Client, Interface};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signals of the text input (read by the text input manager).
#[derive(Default)]
pub struct TextInputV1Events {
    pub on_commit: SignalT<()>,
    pub enable: SignalT<Sp<WlSurfaceResource>>,
    pub disable: SignalT<()>,
    pub reset: SignalT<()>,
    pub destroy: SignalT<()>,
}

/// The text input v1 pending surrounding.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextInputV1PendingSurrounding {
    pub is_pending: bool,
    pub text: String,
    pub cursor: u32,
    pub anchor: u32,
}

/// The text input v1 pending content type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TextInputV1PendingContentType {
    pub is_pending: bool,
    pub hint: u32,
    pub purpose: u32,
}

/// The text input v1.
pub struct TextInputV1 {
    pub(crate) resource: Sp<text_input::ZwpTextInputV1>,
    pub(crate) serial: Mut<u32>,
    pub(crate) active: Mut<bool>,
    pub(crate) events: TextInputV1Events,
    pub(crate) pending_surrounding: Mut<TextInputV1PendingSurrounding>,
    pub(crate) pending_content_type: Mut<TextInputV1PendingContentType>,
    pub(crate) cursor_rectangle: Mut<CBox>,
}

impl Object for TextInputV1 {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(TextInputV1);

impl TextInputV1 {
    /// Creates a new instance.
    pub fn new(this: &Wp<TextInputV1>, resource: Sp<text_input::ZwpTextInputV1>) -> TextInputV1 {
        let s = TextInputV1 {
            resource,
            serial: Mut::new(0),
            active: Mut::new(false),
            events: TextInputV1Events::default(),
            pending_surrounding: Mut::new(TextInputV1PendingSurrounding::default()),
            pending_content_type: Mut::new(TextInputV1PendingContentType::default()),
            cursor_rectangle: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_TEXT_INPUT_V1.pin().destroy_resource_text_input(&this);
            }
        });

        let t = this.clone();
        s.resource.set_activate(move |_p_mgr, _seat, surface| {
            let this = t.pin();
            let surf = WlSurfaceResource::from_resource(surface);
            if !surf.valid() {
                crate::log!(
                    Warn,
                    "Text-input-v1 PTI{:x}: No surface to activate text input on!",
                    t.addr()
                );
                return;
            }

            this.active.set(true);
            this.events.enable.emit(surf);
        });

        let t = this.clone();
        s.resource.set_deactivate(move |_p_mgr, _seat| {
            let this = t.pin();
            this.active.set(false);
            this.events.disable.emit(());
        });

        let t = this.clone();
        s.resource.set_reset(move |_p_mgr| {
            let this = t.pin();
            this.pending_surrounding.borrow_mut().is_pending = false;
            this.pending_content_type.borrow_mut().is_pending = false;
            this.events.reset.emit(());
        });

        let t = this.clone();
        s.resource
            .set_set_surrounding_text(move |_p_mgr, text, cursor, anchor| {
                t.pin()
                    .pending_surrounding
                    .set(TextInputV1PendingSurrounding {
                        is_pending: true,
                        text: text.to_owned(),
                        cursor,
                        anchor,
                    });
            });

        let t = this.clone();
        s.resource
            .set_set_content_type(move |_p_mgr, hint, purpose| {
                let hint = hint.0;
                let purpose = purpose.0;
                t.pin()
                    .pending_content_type
                    .set(TextInputV1PendingContentType {
                        is_pending: true,
                        hint: if hint == text_input::ZwpTextInputV1ContentHint::DEFAULT.0 {
                            text_input::ZwpTextInputV1ContentHint::NONE.0
                        } else {
                            hint
                        },
                        purpose: if purpose > text_input::ZwpTextInputV1ContentPurpose::PASSWORD.0 {
                            hint.wrapping_add(1)
                        } else {
                            hint
                        },
                    });
            });

        let t = this.clone();
        s.resource
            .set_set_cursor_rectangle(move |_p_mgr, x, y, width, height| {
                t.pin().cursor_rectangle.set(CBox::new(
                    x as f64,
                    y as f64,
                    width as f64,
                    height as f64,
                ));
            });

        let t = this.clone();
        s.resource.set_commit_state(move |_p_mgr, serial| {
            let this = t.pin();
            this.serial.set(serial);
            this.events.on_commit.emit(());
        });

        // nothing
        s.resource.set_show_input_panel(|_p_mgr| {});
        s.resource.set_hide_input_panel(|_p_mgr| {});
        s.resource
            .set_set_preferred_language(|_p_mgr, _language| {});
        s.resource.set_invoke_action(|_p_mgr, _button, _index| {});

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        Some(self.resource.client())
    }

    /// Handles enter.
    pub fn enter(&self, surface: Sp<WlSurfaceResource>) {
        self.resource.send_enter(&surface.get_resource());
        self.active.set(true);
    }

    /// Handles leave.
    pub fn leave(&self) {
        self.resource.send_leave();
        self.active.set(false);
    }

    /// Handles preedit cursor.
    pub fn preedit_cursor(&self, index: i32) {
        self.resource.send_preedit_cursor(index);
    }

    /// Handles preedit styling.
    pub fn preedit_styling(
        &self,
        index: u32,
        length: u32,
        style: text_input::ZwpTextInputV1PreeditStyle,
    ) {
        self.resource.send_preedit_styling(index, length, style);
    }

    /// Handles preedit string.
    pub fn preedit_string(&self, serial: u32, text: &str, commit: &str) {
        self.resource.send_preedit_string(serial, text, commit);
    }

    /// Commits the string.
    pub fn commit_string(&self, serial: u32, text: &str) {
        self.resource.send_commit_string(serial, text);
    }

    /// Handles delete surrounding text.
    pub fn delete_surrounding_text(&self, index: i32, length: u32) {
        self.resource.send_delete_surrounding_text(index, length);
    }
}

/// The signals emitted by the text input v1 protocol.
#[derive(Default)]
pub struct TextInputV1ProtocolEvents {
    pub new_text_input: SignalT<Wp<TextInputV1>>,
}

/// The text input v1 protocol: its global and bound objects.
pub struct TextInputV1Protocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: TextInputV1ProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<text_input::ZwpTextInputManagerV1>>>,
    /// The clients.
    clients: Mut<Vec<Sp<TextInputV1>>>,
}

impl Object for TextInputV1Protocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(TextInputV1Protocol: dyn IWaylandProtocol);

impl TextInputV1Protocol {
    /// Creates the text input v1 protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<TextInputV1Protocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> TextInputV1Protocol {
        TextInputV1Protocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: TextInputV1ProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            clients: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource text input.
    pub fn destroy_resource_text_input(&self, client: &TextInputV1) {
        self.clients.erase_if(|other| other.points_to(client));
    }

    /// Destroys the resource manager.
    pub fn destroy_resource_manager(&self, client: &text_input::ZwpTextInputManagerV1) {
        self.managers.erase_if(|other| other.points_to(client));
    }
}

impl IWaylandProtocol for TextInputV1Protocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = text_input::ZwpTextInputManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());

        resource.set_on_destroy(|p_mgr| PROTO_TEXT_INPUT_V1.pin().destroy_resource_manager(p_mgr));
        resource.set_create_text_input(|p_mgr, id| {
            let proto = PROTO_TEXT_INPUT_V1.pin();
            let pti = make_shared_cyclic(|this| {
                TextInputV1::new(
                    this,
                    text_input::ZwpTextInputV1::new(&p_mgr.client(), p_mgr.version(), id),
                )
            });
            proto.clients.push(pti.clone());
            crate::log!(Debug, "New TI V1 at {:x}", pti.addr());

            if !pti.good() {
                crate::log!(Err, "Could not alloc wl_resource for TIV1");
                p_mgr.no_memory();
                proto.destroy_resource_text_input(&pti);
                return;
            }

            proto.events.new_text_input.emit(pti.downgrade());
        });
    }
}

global!(
    /// The process-wide `TextInputV1Protocol` instance.
    pub static PROTO_TEXT_INPUT_V1: TextInputV1Protocol
);

#[cfg(test)]
mod tests {
    // The request handlers of text-input-v1 through an in-process client:
    // their state lives in the text input's `pub(crate)` members, so they
    // are tested here.

    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use hyperwm_test_client::client;
    use hyperwm_test_client::client::text_input_unstable_v1::{
        CcZwpTextInputManagerV1, CcZwpTextInputV1, ZwpTextInputV1ContentHint,
        ZwpTextInputV1ContentPurpose,
    };
    use hyperwm_test_client::client::wayland::{CcWlCompositor, CcWlSeat, CcWlSurface};
    use hyperwm_test_client::harness::TestClient;
    use hyperwm_utils::memory::{make_unique, make_unique_cyclic};
    use hyperwm_wayland_server::Display;

    use super::*;
    use crate::compositor::{Compositor, G_COMPOSITOR};
    use crate::protocols::core::compositor::{PROTO_COMPOSITOR, WlCompositorProtocol};
    use crate::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};

    struct Fixture {
        display: Display,
        tc: TestClient,
        _compositor: Sp<CcWlCompositor>,
        seat: Sp<CcWlSeat>,
        surface: Sp<CcWlSurface>,
        ti: Sp<CcZwpTextInputV1>,
        server: Sp<TextInputV1>,
    }

    impl Fixture {
        fn new() -> Fixture {
            let display = Display::create().expect("display");
            let comp = Compositor::new(true);
            comp.wl_display.set(Some(display.clone()));
            comp.wl_event_loop.set(Some(display.get_event_loop()));
            G_COMPOSITOR.set(make_unique(comp));
            PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
                WlCompositorProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_COMPOSITOR_INTERFACE,
                    6,
                    "WLCompositor",
                )
            }));
            PROTO_SEAT.set(make_unique_cyclic(|this| {
                WlSeatProtocol::new(
                    this,
                    &hyperwm_protocols::wayland::WL_SEAT_INTERFACE,
                    9,
                    "WLSeat",
                )
            }));
            PROTO_TEXT_INPUT_V1.set(make_unique_cyclic(|this| {
                TextInputV1Protocol::new(
                    this,
                    &text_input::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
                    1,
                    "TextInputV1",
                )
            }));

            let created: Rc<RefCell<Option<Wp<TextInputV1>>>> = Rc::new(RefCell::new(None));
            let c = created.clone();
            let _new = PROTO_TEXT_INPUT_V1
                .pin()
                .events
                .new_text_input
                .listen(move |t| *c.borrow_mut() = Some(t.clone()));

            let tc = TestClient::connect(&display);
            let (registry, globals) = tc.globals(&display);
            let compositor = CcWlCompositor::new(TestClient::bind(
                &registry,
                &globals,
                &client::wayland::WL_COMPOSITOR_INTERFACE,
                6,
            ));
            let seat = CcWlSeat::new(TestClient::bind(
                &registry,
                &globals,
                &client::wayland::WL_SEAT_INTERFACE,
                9,
            ));
            let manager = CcZwpTextInputManagerV1::new(TestClient::bind(
                &registry,
                &globals,
                &client::text_input_unstable_v1::ZWP_TEXT_INPUT_MANAGER_V1_INTERFACE,
                1,
            ));
            let surface =
                CcWlSurface::new(compositor.send_create_surface().expect("create_surface"));
            let ti =
                CcZwpTextInputV1::new(manager.send_create_text_input().expect("create_text_input"));
            tc.roundtrip(&display);
            let server = created.borrow().clone().expect("new_text_input").lock();
            assert!(server.valid());
            Fixture {
                display,
                tc,
                _compositor: compositor,
                seat,
                surface,
                ti,
                server,
            }
        }

        fn roundtrip(&self) {
            self.tc.roundtrip(&self.display);
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            self.display.destroy_clients();
            PROTO_TEXT_INPUT_V1.reset();
            PROTO_SEAT.reset();
            PROTO_COMPOSITOR.reset();
            G_COMPOSITOR.reset();
            self.display.destroy();
        }
    }

    fn count(signal: &SignalT<()>) -> (Rc<Cell<u32>>, hyperwm_utils::signal::ListenerHandle) {
        let n = Rc::new(Cell::new(0));
        let c = n.clone();
        let l = signal.listen(move |_| c.set(c.get() + 1));
        (n, l)
    }

    #[test]
    fn activate_and_deactivate() {
        let f = Fixture::new();
        let enabled: Rc<RefCell<Vec<Sp<WlSurfaceResource>>>> = Rc::new(RefCell::new(Vec::new()));
        let e = enabled.clone();
        let _l = f
            .server
            .events
            .enable
            .listen(move |s| e.borrow_mut().push(s.clone()));
        let (disables, _ld) = count(&f.server.events.disable);

        f.ti.send_activate(&f.seat, &f.surface);
        f.roundtrip();
        assert!(f.server.active.get());
        assert_eq!(enabled.borrow().len(), 1);
        let surface_id = f.surface.proxy().expect("surface").id();
        assert_eq!(enabled.borrow()[0].id(), surface_id);

        f.ti.send_deactivate(&f.seat);
        f.roundtrip();
        assert!(!f.server.active.get());
        assert_eq!(disables.get(), 1);

        // enter and leave set the active flag too
        f.server.enter(enabled.borrow()[0].clone());
        assert!(f.server.active.get());
        f.server.leave();
        assert!(!f.server.active.get());
    }

    #[test]
    fn surrounding_text_content_type_and_reset() {
        let f = Fixture::new();
        let (resets, _lr) = count(&f.server.events.reset);

        f.ti.send_set_surrounding_text("hello", 1, 4);
        f.ti.send_set_content_type(
            ZwpTextInputV1ContentHint::LATIN,
            ZwpTextInputV1ContentPurpose::EMAIL,
        );
        f.roundtrip();
        let s = f.server.pending_surrounding.get();
        assert!(s.is_pending);
        assert_eq!((s.text.as_str(), s.cursor, s.anchor), ("hello", 1, 4));
        let ct = f.server.pending_content_type.get();
        assert!(ct.is_pending);
        assert_eq!(ct.hint, ZwpTextInputV1ContentHint::LATIN.0);
        // The hint is stored as the purpose for purposes up to password.
        assert_eq!(ct.purpose, ZwpTextInputV1ContentHint::LATIN.0);

        // The default hint becomes "none"; a purpose past password becomes
        // hint + 1.
        f.ti.send_set_content_type(
            ZwpTextInputV1ContentHint::DEFAULT,
            ZwpTextInputV1ContentPurpose::DATE,
        );
        f.roundtrip();
        let ct = f.server.pending_content_type.get();
        assert_eq!(ct.hint, ZwpTextInputV1ContentHint::NONE.0);
        assert_eq!(ct.purpose, ZwpTextInputV1ContentHint::DEFAULT.0 + 1);

        f.ti.send_reset();
        f.roundtrip();
        assert_eq!(resets.get(), 1);
        assert!(!f.server.pending_surrounding.get().is_pending);
        assert!(!f.server.pending_content_type.get().is_pending);
        // reset keeps the values
        assert_eq!(f.server.pending_surrounding.get().text, "hello");
    }

    #[test]
    fn cursor_rectangle_and_commit_state() {
        let f = Fixture::new();
        let (commits, _lc) = count(&f.server.events.on_commit);
        f.ti.send_set_cursor_rectangle(1, 2, 3, 4);
        f.ti.send_commit_state(42);
        // the requests without an effect
        f.ti.send_show_input_panel();
        f.ti.send_hide_input_panel();
        f.ti.send_set_preferred_language("en");
        f.ti.send_invoke_action(1, 2);
        f.roundtrip();
        assert_eq!(
            f.server.cursor_rectangle.get(),
            CBox::new(1.0, 2.0, 3.0, 4.0)
        );
        assert_eq!(f.server.serial.get(), 42);
        assert_eq!(commits.get(), 1);
        assert!(f.tc.conn.protocol_error().is_none());
    }

    #[test]
    fn client_disconnect_frees_it() {
        let f = Fixture::new();
        let weak = f.server.downgrade();
        assert_eq!(PROTO_TEXT_INPUT_V1.pin().clients.len(), 1);
        assert_eq!(PROTO_TEXT_INPUT_V1.pin().managers.len(), 1);
        f.tc.server_client.destroy();
        // the protocol no longer holds the text input or the manager
        assert!(PROTO_TEXT_INPUT_V1.pin().clients.is_empty());
        assert!(PROTO_TEXT_INPUT_V1.pin().managers.is_empty());
        // the fixture's reference is the last one
        assert!(!weak.expired());
        let (destroys, _ld) = count(&f.server.events.destroy);
        let server = f.server.clone();
        drop(f);
        assert_eq!(destroys.get(), 0);
        drop(server);
        assert!(weak.expired());
        assert_eq!(destroys.get(), 1);
    }
}
