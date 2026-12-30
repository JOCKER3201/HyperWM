// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - The three classes are built with `make_shared_cyclic` because their handlers capture the object; the protocol's handlers use `PROTO_IME`.
// - `destroy_resource_popup`, `destroy_resource_grab` and `destroy_resource_ime` remove one kind of resource each.
// - The popup's surface-destroy listener compares the focused surface with its own and changes nothing.

use hyperwm_protocols::input_method_unstable_v2 as input_method;
use hyperwm_protocols::{text_input_unstable_v3, wayland};
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::state::focus_state::focus_state;
use crate::devices::i_keyboard::IKeyboard;
use crate::helpers::misc_functions::allocate_shm_file;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// Maps the shm file, copies the keymap string into it (`len + 1` bytes, the trailing NUL left zero) and unmaps it; false where the mapping fails.
fn write_keymap(fd: &FileDescriptor, text: &str) -> bool {
    let len = text.len() + 1;
    // SAFETY: `fd` is open for this call.
    let bfd = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd.get()) };
    // SAFETY: a fresh shared mapping of a file only this function touches;
    // it is unmapped before returning and nothing else aliases it.
    unsafe {
        let Ok(ptr) = rustix::mm::mmap(
            std::ptr::null_mut(),
            len,
            rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
            rustix::mm::MapFlags::SHARED,
            bfd,
            0,
        ) else {
            return false;
        };
        std::ptr::copy_nonoverlapping(text.as_ptr(), ptr as *mut u8, text.len());
        let _ = rustix::mm::munmap(ptr, len);
    }
    true
}

/// The signals emitted by the input method v2.
#[derive(Default)]
pub struct InputMethodV2Events {
    pub on_commit: SignalT<()>,
    pub destroy: SignalT<()>,
    pub new_popup: SignalT<Sp<InputMethodPopupV2>>,
}

/// The input method v2 committed string.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputMethodV2CommittedString {
    pub string: String,
    pub committed: bool,
}

/// The input method v2 preedit string.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputMethodV2PreeditString {
    pub string: String,
    pub begin: i32,
    pub end: i32,
    pub committed: bool,
}

/// The input method v2 delete surrounding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct InputMethodV2DeleteSurrounding {
    pub before: u32,
    pub after: u32,
    pub committed: bool,
}

/// The input method v2 state.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InputMethodV2State {
    pub committed_string: InputMethodV2CommittedString,
    pub preedit_string: InputMethodV2PreeditString,
    pub delete_surrounding: InputMethodV2DeleteSurrounding,
}

impl InputMethodV2State {
    /// Resets the object state.
    pub fn reset(&mut self) {
        self.committed_string.committed = false;
        self.delete_surrounding.committed = false;
        self.preedit_string.committed = false;
    }
}

/// The input method v2.
pub struct InputMethodV2 {
    /// The signals this object emits.
    pub events: InputMethodV2Events,
    /// The pending.
    pub pending: Mut<InputMethodV2State>,
    /// The current.
    pub current: Mut<InputMethodV2State>,
    /// The generated protocol resource.
    resource: Sp<input_method::ZwpInputMethodV2>,
    /// The grabs.
    grabs: Mut<Vec<Wp<InputMethodKeyboardGrabV2>>>,
    /// The popups.
    popups: Mut<Vec<Wp<InputMethodPopupV2>>>,
    /// Weak handle to this object, used by handlers that outlive a borrow.
    self_: Mut<Wp<InputMethodV2>>,
    /// The active.
    active: Mut<bool>,
    /// The input rectangle.
    input_rectangle: Mut<CBox>,
}

impl Object for InputMethodV2 {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(InputMethodV2);

impl InputMethodV2 {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<InputMethodV2>,
        resource: Sp<input_method::ZwpInputMethodV2>,
    ) -> InputMethodV2 {
        let s = InputMethodV2 {
            events: InputMethodV2Events::default(),
            pending: Mut::new(InputMethodV2State::default()),
            current: Mut::new(InputMethodV2State::default()),
            resource,
            grabs: Mut::new(Vec::new()),
            popups: Mut::new(Vec::new()),
            self_: Mut::new(Wp::default()),
            active: Mut::new(false),
            input_rectangle: Mut::new(CBox::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_IME.pin().destroy_resource_ime(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.events.destroy.emit(());
            PROTO_IME.pin().destroy_resource_ime(&this);
        });

        let t = this.clone();
        s.resource.set_commit_string(move |_r, str_| {
            let this = t.pin();
            let mut p = this.pending.borrow_mut(); // leaf
            p.committed_string.string = str_.to_owned();
            p.committed_string.committed = true;
        });

        let t = this.clone();
        s.resource
            .set_delete_surrounding_text(move |_r, before, after| {
                let this = t.pin();
                let mut p = this.pending.borrow_mut(); // leaf
                p.delete_surrounding.before = before;
                p.delete_surrounding.after = after;
                p.delete_surrounding.committed = true;
            });

        let t = this.clone();
        s.resource
            .set_set_preedit_string(move |_r, str_, begin, end| {
                let this = t.pin();
                let mut p = this.pending.borrow_mut(); // leaf
                p.preedit_string.string = str_.to_owned();
                p.preedit_string.begin = begin;
                p.preedit_string.end = end;
                p.preedit_string.committed = true;
            });

        let t = this.clone();
        s.resource.set_commit(move |_r, _serial| {
            let this = t.pin();
            let pending = this.pending.get();
            this.current.set(pending);
            this.pending.borrow_mut().reset();
            this.events.on_commit.emit(());
        });

        let t = this.clone();
        s.resource
            .set_get_input_popup_surface(move |r, id, surface| {
                let this = t.pin();
                let proto = PROTO_IME.pin();
                let owner = this.self_.lock();
                let resource = make_shared_cyclic(|p| {
                    InputMethodPopupV2::new(
                        p,
                        input_method::ZwpInputPopupSurfaceV2::new(&r.client(), r.version(), id),
                        owner,
                        WlSurfaceResource::from_resource(surface),
                    )
                });
                proto.popups.push(resource.clone());

                if !resource.good() {
                    r.no_memory();
                    let popped = proto.popups.pop();
                    drop(popped);
                    return;
                }

                crate::log!(Debug, "New IME Popup with resource id {}", id);

                this.popups.push(resource.downgrade());

                this.events.new_popup.emit(resource);
            });

        let t = this.clone();
        s.resource.set_grab_keyboard(move |r, id| {
            let this = t.pin();
            let proto = PROTO_IME.pin();
            let owner = this.self_.lock();
            let resource = make_shared_cyclic(|g| {
                InputMethodKeyboardGrabV2::new(
                    g,
                    input_method::ZwpInputMethodKeyboardGrabV2::new(&r.client(), r.version(), id),
                    owner,
                )
            });
            proto.grabs.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let popped = proto.grabs.pop();
                drop(popped);
                return;
            }

            crate::log!(Debug, "New IME Grab with resource id {}", id);

            this.grabs.push(resource.downgrade());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Activates the object state.
    pub fn activate(&self) {
        if self.active.get() {
            return;
        }
        self.resource.send_activate();
        self.active.set(true);
    }

    /// Deactivates the object state.
    pub fn deactivate(&self) {
        if !self.active.get() {
            return;
        }
        self.resource.send_deactivate();
        self.active.set(false);
    }

    /// Handles surrounding text.
    pub fn surrounding_text(&self, text: &str, cursor: u32, anchor: u32) {
        self.resource.send_surrounding_text(text, cursor, anchor);
    }

    /// Handles text change cause.
    pub fn text_change_cause(
        &self,
        change_cause: text_input_unstable_v3::ZwpTextInputV3ChangeCause,
    ) {
        self.resource.send_text_change_cause(change_cause);
    }

    /// Handles text content type.
    pub fn text_content_type(
        &self,
        hint: text_input_unstable_v3::ZwpTextInputV3ContentHint,
        purpose: text_input_unstable_v3::ZwpTextInputV3ContentPurpose,
    ) {
        self.resource.send_content_type(hint, purpose);
    }

    /// Handles done.
    pub fn done(&self) {
        self.resource.send_done();
    }

    /// Handles unavailable.
    pub fn unavailable(&self) {
        self.resource.send_unavailable();
    }

    /// Returns whether it has grab.
    pub fn has_grab(&self) -> bool {
        !self.grabs.is_empty()
    }

    /// Grabs the client.
    pub fn grab_client(&self) -> Option<Client> {
        if self.grabs.is_empty() {
            return None;
        }

        for gw in self.grabs.snapshot() {
            let g = gw.lock();

            if !g.valid() {
                continue;
            }

            return g.client();
        }

        None
    }

    /// Sends the input rectangle event.
    pub fn send_input_rectangle(&self, box_: CBox) {
        self.input_rectangle.set(box_);
        for wp in self.popups.snapshot() {
            let p = wp.lock();

            if !p.valid() {
                continue;
            }

            p.send_input_rectangle(self.input_rectangle.get());
        }
    }

    /// Sends the key event.
    pub fn send_key(&self, time: u32, key: u32, state: wayland::WlKeyboardKeyState) {
        for gw in self.grabs.snapshot() {
            let g = gw.lock();

            if !g.valid() {
                continue;
            }

            g.send_key(time, key, state);
        }
    }

    /// Sends the mods event.
    pub fn send_mods(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        for gw in self.grabs.snapshot() {
            let g = gw.lock();

            if !g.valid() {
                continue;
            }

            g.send_mods(depressed, latched, locked, group);
        }
    }

    /// Sets the keyboard.
    pub fn set_keyboard(&self, keyboard: Sp<dyn IKeyboard>) {
        for gw in self.grabs.snapshot() {
            let g = gw.lock();

            if !g.valid() {
                continue;
            }

            g.send_keyboard_data(keyboard.clone());
        }
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        Some(self.resource.client())
    }
}

/// The input method keyboard grab v2.
pub struct InputMethodKeyboardGrabV2 {
    /// The generated protocol resource.
    resource: Sp<input_method::ZwpInputMethodKeyboardGrabV2>,
    /// The owner.
    owner: Mut<Wp<InputMethodV2>>,
    /// The last keyboard.
    last_keyboard: Mut<Wp<dyn IKeyboard>>,
}

impl Object for InputMethodKeyboardGrabV2 {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if !self.owner.expired() {
            self.owner.pin().grabs.erase_if(|g| g.expired());
        }
    }
}
hyperwm_utils::impl_castable!(InputMethodKeyboardGrabV2);

impl InputMethodKeyboardGrabV2 {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<InputMethodKeyboardGrabV2>,
        resource: Sp<input_method::ZwpInputMethodKeyboardGrabV2>,
        owner: Sp<InputMethodV2>,
    ) -> InputMethodKeyboardGrabV2 {
        let s = InputMethodKeyboardGrabV2 {
            resource,
            owner: Mut::new(owner.downgrade()),
            last_keyboard: Mut::new(Wp::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_release(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_IME.pin().destroy_resource_grab(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_IME.pin().destroy_resource_grab(&this);
            }
        });

        let keyboard = G_SEAT_MANAGER.pin().keyboard.get();
        if !keyboard.valid() {
            crate::log!(Err, "IME called but no active keyboard???");
            return s;
        }

        s.send_keyboard_data(keyboard.lock());

        s
    }

    /// Sends the keyboard data event.
    pub fn send_keyboard_data(&self, keyboard: Sp<dyn IKeyboard>) {
        if keyboard == self.last_keyboard.get() {
            return;
        }

        self.last_keyboard.set(keyboard.downgrade());

        let kb = keyboard.keyboard_base();
        let keymap = kb.xkb_keymap_v1_string.get();
        let keymap_fd = allocate_shm_file(keymap.len() + 1);
        if !keymap_fd.is_valid() {
            crate::log!(Err, "Failed to create a keymap file for keyboard grab");
            return;
        }

        if !write_keymap(&keymap_fd, &keymap) {
            crate::log!(Err, "Failed to mmap a keymap file for keyboard grab");
            return;
        }

        // SAFETY: `keymap_fd` stays open for this call.
        let bfd = unsafe { std::os::fd::BorrowedFd::borrow_raw(keymap_fd.get()) };
        self.resource.send_keymap(
            wayland::WlKeyboardKeymapFormat::XKB_V1,
            bfd,
            (keymap.len() + 1) as u32,
        );

        let mods = kb.modifiers_state.get();
        self.send_mods(mods.depressed, mods.latched, mods.locked, mods.group);

        self.resource
            .send_repeat_info(kb.repeat_rate.get(), kb.repeat_delay.get());
    }

    /// Sends the key event.
    pub fn send_key(&self, time: u32, key: u32, state: wayland::WlKeyboardKeyState) {
        let serial = G_SEAT_MANAGER.pin().next_serial(
            G_SEAT_MANAGER
                .pin()
                .seat_resource_for_client(&self.resource.client()),
            false,
        );

        self.resource.send_key(serial, time, key, state);
    }

    /// Sends the mods event.
    pub fn send_mods(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let serial = G_SEAT_MANAGER.pin().next_serial(
            G_SEAT_MANAGER
                .pin()
                .seat_resource_for_client(&self.resource.client()),
            false,
        );

        self.resource
            .send_modifiers(serial, depressed, latched, locked, group);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the owner.
    pub fn get_owner(&self) -> Sp<InputMethodV2> {
        self.owner.lock()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        if self.resource.resource().is_some() {
            Some(self.resource.client())
        } else {
            None
        }
    }
}

/// The signals emitted by the input method popup v2.
#[derive(Default)]
pub struct InputMethodPopupV2Events {
    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub commit: SignalT<()>,
    pub destroy: SignalT<()>,
}

/// The signal listeners of the input method popup v2.
#[derive(Default)]
pub struct InputMethodPopupV2Listeners {
    pub destroy_surface: ListenerHandle,
    pub commit_surface: ListenerHandle,
}

/// The input method popup v2.
pub struct InputMethodPopupV2 {
    /// The signals this object emits.
    pub events: InputMethodPopupV2Events,
    /// The mapped.
    pub mapped: Mut<bool>,
    /// The generated protocol resource.
    resource: Sp<input_method::ZwpInputPopupSurfaceV2>,
    /// The owner.
    owner: Mut<Wp<InputMethodV2>>,
    /// The surface.
    surface: Mut<Wp<WlSurfaceResource>>,
    /// The signal listeners of this object.
    listeners: Mut<InputMethodPopupV2Listeners>,
}

impl Object for InputMethodPopupV2 {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if !self.owner.expired() {
            self.owner.pin().popups.erase_if(|p| p.expired());
        }

        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(InputMethodPopupV2);

impl InputMethodPopupV2 {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<InputMethodPopupV2>,
        resource: Sp<input_method::ZwpInputPopupSurfaceV2>,
        owner: Sp<InputMethodV2>,
        surface: Sp<WlSurfaceResource>,
    ) -> InputMethodPopupV2 {
        let s = InputMethodPopupV2 {
            events: InputMethodPopupV2Events::default(),
            mapped: Mut::new(false),
            resource,
            owner: Mut::new(owner.downgrade()),
            surface: Mut::new(Wp::default()),
            listeners: Mut::new(InputMethodPopupV2Listeners::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_IME.pin().destroy_resource_popup(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_IME.pin().destroy_resource_popup(&this);
            }
        });

        s.surface.set(surface.downgrade());

        let t = this.clone();
        let destroy_surface = surface.events.destroy.listen(move |_| {
            let this = t.pin();
            if this.mapped.get() {
                this.events.unmap.emit(());
            }

            let old = std::mem::take(&mut *this.listeners.borrow_mut());
            drop(old);

            let _ = focus_state().surface() == this.surface.get();

            this.surface.reset();
        });
        s.listeners.borrow_mut().destroy_surface = destroy_surface;

        let t = this.clone();
        let commit_surface = surface.events.commit.listen(move |_| {
            let this = t.pin();
            let surf = this.surface.lock();
            let has_texture = surf.current.borrow().texture.valid();
            if has_texture && !this.mapped.get() {
                this.mapped.set(true);
                surf.map();
                this.events.map.emit(());
                return;
            }

            if !has_texture && this.mapped.get() {
                this.mapped.set(false);
                surf.unmap();
                this.events.unmap.emit(());
                return;
            }

            this.events.commit.emit(());
        });
        s.listeners.borrow_mut().commit_surface = commit_surface;

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the input rectangle event.
    pub fn send_input_rectangle(&self, box_: CBox) {
        self.resource.send_text_input_rectangle(
            box_.x as i32,
            box_.y as i32,
            box_.w as i32,
            box_.h as i32,
        );
    }

    /// Returns the surface.
    pub fn surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.lock()
    }
}

/// The signals emitted by the input method v2 protocol.
#[derive(Default)]
pub struct InputMethodV2ProtocolEvents {
    pub new_ime: SignalT<Sp<InputMethodV2>>,
}

/// The input method v2 protocol: its global and bound objects.
pub struct InputMethodV2Protocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: InputMethodV2ProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<input_method::ZwpInputMethodManagerV2>>>,
    /// The imes.
    imes: Mut<Vec<Sp<InputMethodV2>>>,
    /// The grabs.
    grabs: Mut<Vec<Sp<InputMethodKeyboardGrabV2>>>,
    /// The popups.
    popups: Mut<Vec<Sp<InputMethodPopupV2>>>,
}

impl Object for InputMethodV2Protocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(InputMethodV2Protocol: dyn IWaylandProtocol);

impl InputMethodV2Protocol {
    /// Creates the input method v2 protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<InputMethodV2Protocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> InputMethodV2Protocol {
        InputMethodV2Protocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: InputMethodV2ProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            imes: Mut::new(Vec::new()),
            grabs: Mut::new(Vec::new()),
            popups: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &input_method::ZwpInputMethodManagerV2) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource popup.
    fn destroy_resource_popup(&self, popup: &InputMethodPopupV2) {
        self.popups.erase_if(|other| other.points_to(popup));
    }

    /// Destroys the resource grab.
    fn destroy_resource_grab(&self, grab: &InputMethodKeyboardGrabV2) {
        self.grabs.erase_if(|other| other.points_to(grab));
    }

    /// Destroys the resource IME.
    fn destroy_resource_ime(&self, ime: &InputMethodV2) {
        self.imes.erase_if(|other| other.points_to(ime));
    }

    /// Handles get IME.
    fn on_get_ime(&self, mgr: &input_method::ZwpInputMethodManagerV2, _seat: &Resource, id: u32) {
        let resource = make_shared_cyclic(|this| {
            InputMethodV2::new(
                this,
                input_method::ZwpInputMethodV2::new(&mgr.client(), mgr.version(), id),
            )
        });
        self.imes.push(resource.clone());

        if !resource.good() {
            mgr.no_memory();
            let popped = self.imes.pop();
            drop(popped);
            return;
        }

        resource.self_.set(resource.downgrade());

        crate::log!(Debug, "New IME with resource id {}", id);

        self.events.new_ime.emit(resource);
    }
}

impl IWaylandProtocol for InputMethodV2Protocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = input_method::ZwpInputMethodManagerV2::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_IME.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_IME.pin().on_manager_resource_destroy(p_mgr));
        resource
            .set_get_input_method(|p_mgr, seat, id| PROTO_IME.pin().on_get_ime(p_mgr, seat, id));
    }
}

global!(
    /// The process-wide `InputMethodV2Protocol` instance.
    pub static PROTO_IME: InputMethodV2Protocol
);
