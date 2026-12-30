// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `VirtualKeyboardV1Resource` is built with `make_shared_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_VIRTUAL_KEYBOARD`.
// - The keymap is read up to the first NUL (a C string): the mapped bytes up to the first NUL go to `xkb_keymap_new_from_buffer`. The keymap fd is an `OwnedFd` closed when the handler returns.
// - Keymap and context reference counting is the `Rc` of hyperwm-xkb.

use std::os::fd::{AsFd, OwnedFd};
use std::path::Path;

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::Integer;
use hyperwm_protocols::virtual_keyboard_unstable_v1 as virtual_keyboard;
use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::SignalT;
use hyperwm_wayland_server::{Client, Interface, Resource};
use hyperwm_xkb::context::xkb_context_new;
use hyperwm_xkb::keymap::xkb_keymap_new_from_buffer;
use hyperwm_xkb::{XKB_CONTEXT_NO_FLAGS, XKB_KEYMAP_COMPILE_NO_FLAGS, XKB_KEYMAP_FORMAT_TEXT_V2};

use crate::devices::i_keyboard::{KeyboardKeyEvent, KeyboardKeymapEvent, KeyboardModifiersEvent};
use crate::helpers::misc_functions::{binary_name_for_wl_client, device_name_to_internal_string};
use crate::helpers::time::time;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// Returns the virtual keyboard name for client.
fn virtual_keyboard_name_for_wl_client(client: &Client) -> String {
    let mut name = String::from("hyperwm-virtual-keyboard");

    let pvknameproc = ConfigValue::<Integer>::new("misc:name_vk_after_proc");
    if pvknameproc.get() == 0 {
        return name;
    }

    name += "-";
    let clientname = binary_name_for_wl_client(Some(client));
    if let Ok(clientname) = clientname {
        let path = Path::new(&clientname);
        if let Some(filename) = path.file_name() {
            let name_ = device_name_to_internal_string(&filename.to_string_lossy());
            name += &name_;
            return name;
        }
    }

    name += "unknown";
    name
}

/// Maps the client's keymap read-only and private, copies it out and unmaps it; `None` where the mapping fails.
fn read_keymap(fd: &OwnedFd, len: u32) -> Option<Vec<u8>> {
    let len = len as usize;
    // SAFETY: a fresh private read-only mapping of the client's file; the
    // bytes are copied out and the mapping is unmapped before returning.
    unsafe {
        let ptr = rustix::mm::mmap(
            std::ptr::null_mut(),
            len,
            rustix::mm::ProtFlags::READ,
            rustix::mm::MapFlags::PRIVATE,
            fd.as_fd(),
            0,
        )
        .ok()?;
        let bytes = std::slice::from_raw_parts(ptr as *const u8, len).to_vec();
        let _ = rustix::mm::munmap(ptr, len);
        Some(bytes)
    }
}

/// The signals emitted by the virtual keyboard v1 resource.
#[derive(Default)]
pub struct VirtualKeyboardV1ResourceEvents {
    pub destroy: SignalT<()>,
    pub key: SignalT<KeyboardKeyEvent>,
    pub modifiers: SignalT<KeyboardModifiersEvent>,
    pub keymap: SignalT<KeyboardKeymapEvent>,
}

/// The virtual keyboard v1 resource.
pub struct VirtualKeyboardV1Resource {
    /// The signals this object emits.
    pub events: VirtualKeyboardV1ResourceEvents,
    /// The name.
    pub name: Mut<String>,
    /// The generated protocol resource.
    resource: Sp<virtual_keyboard::ZwpVirtualKeyboardV1>,
    /// The has keymap.
    has_keymap: Mut<bool>,
    /// The pressed.
    pressed: Mut<Vec<u32>>,
}

impl Object for VirtualKeyboardV1Resource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(VirtualKeyboardV1Resource);

impl VirtualKeyboardV1Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<VirtualKeyboardV1Resource>,
        resource: Sp<virtual_keyboard::ZwpVirtualKeyboardV1>,
    ) -> VirtualKeyboardV1Resource {
        let s = VirtualKeyboardV1Resource {
            events: VirtualKeyboardV1ResourceEvents::default(),
            name: Mut::new(String::new()),
            resource,
            has_keymap: Mut::new(false),
            pressed: Mut::new(Vec::new()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                this.destroy();
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                this.destroy();
            }
        });

        let t = this.clone();
        s.resource.set_key(move |r, time_ms, key, state| {
            let this = t.pin();
            if !this.has_keymap.get() {
                r.error(
                    virtual_keyboard::ZwpVirtualKeyboardV1Error::NO_KEYMAP,
                    "Key event received before a keymap was set",
                );
                return;
            }

            this.events.key.emit(KeyboardKeyEvent {
                time_ms,
                keycode: key,
                state: wayland::WlKeyboardKeyState(state),
                ..Default::default()
            });

            let contains = this.pressed.any(|p| *p == key);
            if state != 0 && !contains {
                this.pressed.push(key);
            } else if state == 0 && contains {
                this.pressed.erase_if(|p| *p == key);
            }
        });

        let t = this.clone();
        s.resource
            .set_modifiers(move |r, depressed, latched, locked, group| {
                let this = t.pin();
                if !this.has_keymap.get() {
                    r.error(
                        virtual_keyboard::ZwpVirtualKeyboardV1Error::NO_KEYMAP,
                        "Mods event received before a keymap was set",
                    );
                    return;
                }

                this.events.modifiers.emit(KeyboardModifiersEvent {
                    depressed,
                    latched,
                    locked,
                    group,
                });
            });

        let t = this.clone();
        s.resource.set_keymap(move |r, _fmt, fd, len| {
            let this = t.pin();
            let xkb_context = xkb_context_new(XKB_CONTEXT_NO_FLAGS);
            let keymap_fd = fd;
            let Some(xkb_context) = xkb_context else {
                crate::log!(Err, "xkbContext creation failed");
                r.no_memory();
                return;
            };

            let Some(keymap_data) = read_keymap(&keymap_fd, len) else {
                crate::log!(Err, "keymapData alloc failed");
                drop(xkb_context);
                r.no_memory();
                return;
            };

            let end = keymap_data
                .iter()
                .position(|b| *b == 0)
                .unwrap_or(keymap_data.len());
            let xkb_keymap = xkb_keymap_new_from_buffer(
                &xkb_context,
                Some(&keymap_data[..end]),
                XKB_KEYMAP_FORMAT_TEXT_V2,
                XKB_KEYMAP_COMPILE_NO_FLAGS,
            );
            drop(keymap_data);

            let Some(xkb_keymap) = xkb_keymap else {
                crate::log!(Err, "xkbKeymap creation failed");
                drop(xkb_context);
                r.no_memory();
                return;
            };

            this.events.keymap.emit(KeyboardKeymapEvent {
                keymap: Some(xkb_keymap.clone()),
            });
            this.has_keymap.set(true);

            drop(xkb_keymap);
            drop(xkb_context);
        });

        s.name
            .set(virtual_keyboard_name_for_wl_client(&s.resource.client()));

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        if self.resource.resource().is_some() {
            Some(self.resource.client())
        } else {
            None
        }
    }

    /// Releases the pressed.
    fn release_pressed(&self) {
        for p in self.pressed.snapshot() {
            self.events.key.emit(KeyboardKeyEvent {
                time_ms: time::millis_steady(&time::steady_now()) as u32,
                keycode: p,
                state: wayland::WlKeyboardKeyState::RELEASED,
                ..Default::default()
            });
        }

        self.pressed.clear();
    }

    /// Destroys the object state.
    fn destroy(&self) {
        let releasepressed = crate::config::config_manager::mgr()
            .expect("config_manager::mgr() is null")
            .get_device_int(
                &self.name.get(),
                "release_pressed_on_close",
                "input:virtualkeyboard:release_pressed_on_close",
            );
        if releasepressed != 0 {
            self.release_pressed();
        }
        self.events.destroy.emit(());
        PROTO_VIRTUAL_KEYBOARD.pin().destroy_resource(self);
    }
}

/// The signals emitted by the virtual keyboard protocol.
#[derive(Default)]
pub struct VirtualKeyboardProtocolEvents {
    pub new_keyboard: SignalT<Sp<VirtualKeyboardV1Resource>>,
}

/// The virtual keyboard protocol: its global and bound objects.
pub struct VirtualKeyboardProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: VirtualKeyboardProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<virtual_keyboard::ZwpVirtualKeyboardManagerV1>>>,
    /// The keyboards.
    keyboards: Mut<Vec<Sp<VirtualKeyboardV1Resource>>>,
}

impl Object for VirtualKeyboardProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(VirtualKeyboardProtocol: dyn IWaylandProtocol);

impl VirtualKeyboardProtocol {
    /// Creates the virtual keyboard protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<VirtualKeyboardProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> VirtualKeyboardProtocol {
        VirtualKeyboardProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: VirtualKeyboardProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            keyboards: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &virtual_keyboard::ZwpVirtualKeyboardManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource.
    fn destroy_resource(&self, keeb: &VirtualKeyboardV1Resource) {
        self.keyboards.erase_if(|other| other.points_to(keeb));
    }

    /// Handles create keeb.
    fn on_create_keeb(
        &self,
        p_mgr: &virtual_keyboard::ZwpVirtualKeyboardManagerV1,
        _seat: &Resource,
        id: u32,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            VirtualKeyboardV1Resource::new(
                this,
                virtual_keyboard::ZwpVirtualKeyboardV1::new(&client, p_mgr.version(), id),
            )
        });
        self.keyboards.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.keyboards.pop();
            drop(popped);
            return;
        }

        crate::log!(Debug, "New VKeyboard at id {}", id);

        self.events.new_keyboard.emit(resource);
    }
}

impl IWaylandProtocol for VirtualKeyboardProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = virtual_keyboard::ZwpVirtualKeyboardManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_VIRTUAL_KEYBOARD.pin().on_manager_resource_destroy(p));

        resource.set_create_virtual_keyboard(|p_mgr, seat, id| {
            PROTO_VIRTUAL_KEYBOARD.pin().on_create_keeb(p_mgr, seat, id)
        });
    }
}

global!(
    /// The process-wide `VirtualKeyboardProtocol` instance.
    pub static PROTO_VIRTUAL_KEYBOARD: VirtualKeyboardProtocol
);
