// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.
//
// libeis is hyperwm-eis (the Rust implementation of libei 1.6.0's server side); `eis_*` handles are its clonable handles (their drop is the unref), and a constructor returning NULL is `None`/`Err`.
// `Eis::create` is `make_unique_cyclic(|this| Eis::new(this, name))`: the event source's callback captures the object as a weak pointer.
// The event source is added on the compositor's Wayland event loop when the compositor has one; without it (tests) the caller dispatches with `poll_events`.
// The socket path is `$XDG_RUNTIME_DIR/<socket name>`; `Eis::new_at`/`create_at` take the full path (tests put it under their target directory).

use std::os::fd::{AsFd, AsRawFd, BorrowedFd};

use hyperwm_eis as libeis;
use hyperwm_utils::memory::{Mut, Object, Up, Wp, make_unique_cyclic};
use hyperwm_wayland_server::{EventSource, FdMask};

use crate::compositor::G_COMPOSITOR;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// libei does not guarantee a client name.
fn get_client_name(client: Option<&libeis::Client>) -> String {
    client
        .and_then(|c| c.name())
        .unwrap_or_else(|| "<unnamed>".to_string())
}

/// The keymap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Keymap {
    fd: i32,
    size: u32,
}

/// The EIS client.
#[derive(Default)]
struct EisClient {
    handle: Option<libeis::Client>,
    seat: Option<libeis::Seat>,

    pointer: Option<libeis::Device>,
    keyboard: Option<libeis::Device>,
}

/// Responsible for creating a socket for input communication.
pub struct Eis {
    pub socket_path: Mut<String>,
    client: Mut<EisClient>,
    #[allow(dead_code)] // set and never read
    stop: Mut<bool>,
    eis_ctx: Mut<Option<libeis::Eis>>,
    event_source: Mut<Option<EventSource>>,
}

impl Object for Eis {
    /// Releases the resources of the object.
    fn destructor(&self) {
        if let Some(source) = self.event_source.take() {
            source.remove();
        }

        if let Some(ctx) = self.eis_ctx.take() {
            crate::log!(Info, "[EIS] Server fd {} destroyed", ctx.fd().as_raw_fd());
            drop(ctx);
        }
    }
}
hyperwm_utils::impl_castable!(Eis);

impl Eis {
    pub fn create(socket_name: &str) -> Up<Eis> {
        make_unique_cyclic(|this| Eis::new(this, socket_name.to_string()))
    }

    /// Creates the object on a full socket path (tests put it
    /// under their target directory).
    pub fn create_at(socket_path: String) -> Up<Eis> {
        make_unique_cyclic(|this| Eis::new_at(this, socket_path))
    }

    /// Creates the object with the socket under `$XDG_RUNTIME_DIR` (built with
    /// make_unique_cyclic: the event source's callback holds `this`).
    pub fn new(this: &Wp<Eis>, socket_name: String) -> Eis {
        crate::log!(Info, "[EIS] Init socket: {}", socket_name);

        let socket_path = match std::env::var_os("XDG_RUNTIME_DIR") {
            Some(xdg) => format!("{}/{}", xdg.to_string_lossy(), socket_name),
            None => String::new(),
        };

        Eis::new_at(this, socket_path)
    }

    /// The constructor's body on a full socket path (empty: no socket).
    pub fn new_at(this: &Wp<Eis>, socket_path: String) -> Eis {
        let s = Eis {
            socket_path: Mut::new(socket_path),
            client: Mut::new(EisClient::default()),
            stop: Mut::new(false),
            eis_ctx: Mut::new(None),
            event_source: Mut::new(None),
        };

        let path = s.socket_path.get();
        if path.is_empty() {
            crate::log!(Err, "[EIS] Socket path is empty");
            return s;
        }

        let Ok(ctx) = libeis::Eis::new() else {
            crate::log!(Err, "[EIS] Cannot create eis context");
            return s;
        };

        if ctx.setup_backend_socket(&path).is_err() {
            crate::log!(Err, "[EIS] Cannot init eis socket on {}", path);
            s.eis_ctx.set(Some(ctx));
            return s;
        }
        crate::log!(Info, "[EIS] Listening on {}", path);

        let event_loop = G_COMPOSITOR.try_pin().and_then(|c| c.wl_event_loop.get());
        if let Some(event_loop) = event_loop {
            let this = this.clone();
            match event_loop.add_fd(ctx.fd(), FdMask::READABLE, move |_fd, _mask| {
                this.try_pin().map_or(0, |e| e.poll_events())
            }) {
                Ok(source) => s.event_source.set(Some(source)),
                Err(err) => crate::log!(Err, "[EIS] Cannot watch the eis fd: {}", err),
            }
        }

        s.eis_ctx.set(Some(ctx));
        s
    }

    pub fn poll_events(&self) -> i32 {
        let Some(ctx) = self.eis_ctx.get() else {
            return 0;
        };

        ctx.dispatch();

        // Pull every available events
        while let Some(e) = ctx.get_event() {
            let rc = self.on_event(&e);
            drop(e);
            if rc != 0 {
                break;
            }
        }

        0
    }

    fn on_event(&self, e: &libeis::Event) -> i32 {
        match e.event_type() {
            libeis::EventType::ClientConnect => {
                let eis_client = e.client();
                crate::log!(
                    Info,
                    "[EIS] {} client connected: {}",
                    if eis_client.is_sender() {
                        "Sender"
                    } else {
                        "Receiver"
                    },
                    get_client_name(Some(&eis_client))
                );

                if eis_client.is_sender() {
                    crate::log!(
                        Warn,
                        "[EIS] Unexpected sender client {} connected to input capture session",
                        get_client_name(Some(&eis_client))
                    );
                    eis_client.disconnect();
                    return 0;
                }

                if self.client.borrow().handle.is_some() {
                    crate::log!(
                        Warn,
                        "[EIS] Unexpected additional client {} connected to input capture session",
                        get_client_name(Some(&eis_client))
                    );
                    eis_client.disconnect();
                    return 0;
                }

                self.client.borrow_mut().handle = Some(eis_client.clone());

                eis_client.connect();
                crate::log!(Info, "[EIS] Creating new default seat");
                let seat = eis_client.new_seat("default");

                seat.configure_capability(libeis::DeviceCapability::Pointer);
                seat.configure_capability(libeis::DeviceCapability::Button);
                seat.configure_capability(libeis::DeviceCapability::Scroll);
                seat.configure_capability(libeis::DeviceCapability::Keyboard);
                seat.add();
                self.client.borrow_mut().seat = Some(seat);
            }
            libeis::EventType::ClientDisconnect => {
                let eis_client = e.client();
                crate::log!(
                    Info,
                    "[EIS] {} disconnected",
                    get_client_name(Some(&eis_client))
                );
                eis_client.disconnect();

                let seat = self.client.borrow_mut().seat.take();
                drop(seat);
                self.clear_pointer();
                self.clear_keyboard();
                let handle = self.client.borrow_mut().handle.take();
                drop(handle);
            }
            libeis::EventType::SeatBind => {
                crate::log!(Info, "[EIS] Binding seats...");

                if e.seat_has_capability(libeis::DeviceCapability::Pointer)
                    && e.seat_has_capability(libeis::DeviceCapability::Button)
                    && e.seat_has_capability(libeis::DeviceCapability::Scroll)
                {
                    self.ensure_pointer();
                } else {
                    self.clear_pointer();
                }

                if e.seat_has_capability(libeis::DeviceCapability::Keyboard) {
                    self.ensure_keyboard();
                } else {
                    self.clear_keyboard();
                }
            }
            libeis::EventType::DeviceClosed => {
                let device = e.device();
                let (pointer, keyboard) = {
                    let c = self.client.borrow();
                    (c.pointer.clone(), c.keyboard.clone())
                };
                if device.is_some() && device == pointer {
                    self.clear_pointer();
                } else if device.is_some() && device == keyboard {
                    self.clear_keyboard();
                } else {
                    crate::log!(Warn, "[EIS] Unknown device to close");
                }
            }
            _ => return 0,
        }
        0
    }

    fn ensure_pointer(&self) {
        if self.client.borrow().pointer.is_some() {
            return;
        }
        let Some(seat) = self.client.borrow().seat.clone() else {
            return;
        };

        crate::log!(Info, "[EIS] Creating pointer");
        let pointer = seat.new_device();
        pointer.configure_name("captured relative pointer");
        pointer.configure_capability(libeis::DeviceCapability::Pointer);
        pointer.configure_capability(libeis::DeviceCapability::Button);
        pointer.configure_capability(libeis::DeviceCapability::Scroll);

        for o in monitor_state().monitors() {
            let Some(r) = pointer.new_region() else {
                continue;
            };

            let position = o.position.get();
            let size = o.size.get();
            // the region offset and size take u32; the doubles convert with `as`, which truncates.
            r.set_offset(position.x as u32, position.y as u32);
            r.set_size(size.x as u32, size.y as u32);
            r.set_physical_scale(o.scale.get() as f64);
            r.add();
            drop(r);
        }

        pointer.add();
        pointer.resume();

        self.client.borrow_mut().pointer = Some(pointer);
    }

    fn ensure_keyboard(&self) {
        if self.client.borrow().keyboard.is_some() {
            return;
        }
        let Some(seat) = self.client.borrow().seat.clone() else {
            return;
        };

        crate::log!(Info, "[EIS] Creating keyboard");
        let keyboard = seat.new_device();
        keyboard.configure_name("captured keyboard");
        keyboard.configure_capability(libeis::DeviceCapability::Keyboard);

        let keymap = self.get_keymap();
        if keymap.fd != -1 {
            crate::log!(Info, "[EIS] Using keymap {}", keymap.fd);
            // SAFETY: the descriptor is the seat keyboard's keymap fd, which the keyboard keeps open; libeis duplicates what it keeps.
            let fd = unsafe { BorrowedFd::borrow_raw(keymap.fd) };
            match keyboard.new_keymap(libeis::KeymapType::Xkb, fd.as_fd(), keymap.size as usize) {
                Some(eis_keymap) => {
                    eis_keymap.add();
                    drop(eis_keymap);
                }
                None => crate::log!(Info, "[EIS] Cannot open keymap"),
            }
        }

        keyboard.add();
        keyboard.resume();

        self.client.borrow_mut().keyboard = Some(keyboard);
    }

    /// The keymap.
    fn get_keymap(&self) -> Keymap {
        let mut keymap = Keymap {
            fd: -1,
            size: u32::MAX,
        };

        let Some(seat) = G_SEAT_MANAGER.try_pin() else {
            return keymap;
        };
        let keyboard = seat.keyboard.borrow().lock();
        if !keyboard.valid() {
            return keymap;
        }

        let base = keyboard.keyboard_base();
        let size = base.xkb_keymap_string.borrow().len() as i32 + 1;
        let fd = base.xkb_keymap_fd.borrow().get();
        keymap.size = size as u32;
        keymap.fd = fd;
        keymap
    }

    fn clear_pointer(&self) {
        let Some(pointer) = self.client.borrow_mut().pointer.take() else {
            return;
        };
        crate::log!(Info, "[EIS] Clearing pointer");

        pointer.remove();
        drop(pointer);
    }

    fn clear_keyboard(&self) {
        let Some(keyboard) = self.client.borrow_mut().keyboard.take() else {
            return;
        };
        crate::log!(Info, "[EIS] Clearing keyboard");

        keyboard.remove();
        drop(keyboard);
    }

    /// A new client's end of a socket pair, or -1.
    pub fn get_file_descriptor(&self) -> i32 {
        let Some(ctx) = self.eis_ctx.get() else {
            return -1;
        };

        match ctx.backend_fd_add_client() {
            Ok(fd) => std::os::fd::IntoRawFd::into_raw_fd(fd),
            Err(err) => -(err.raw_os_error()),
        }
    }

    pub fn start_emulating(&self, sequence: i32) {
        crate::log!(Info, "[EIS] Start Emulating");

        let (pointer, keyboard) = self.devices();
        if let Some(pointer) = pointer {
            pointer.start_emulating(sequence as u32);
        }

        if let Some(keyboard) = keyboard {
            keyboard.start_emulating(sequence as u32);
        }
    }

    pub fn stop_emulating(&self) {
        crate::log!(Info, "[EIS] Stop Emulating");

        let (pointer, keyboard) = self.devices();
        if let Some(pointer) = pointer {
            pointer.stop_emulating();
        }

        if let Some(keyboard) = keyboard {
            keyboard.stop_emulating();
        }
    }

    pub fn reset_keyboard(&self) {
        // We don't re-create the keyboard if it doesn't exist
        if self.client.borrow().keyboard.is_none() {
            return;
        }
        self.clear_keyboard();
        self.ensure_keyboard();
    }

    pub fn reset_pointer(&self) {
        // We don't re-create the pointer if it doesn't exist
        if self.client.borrow().pointer.is_none() {
            return;
        }
        self.clear_pointer();
        self.ensure_pointer();
    }

    pub fn send_motion(&self, x: f64, y: f64) {
        let Some(pointer) = self.client.borrow().pointer.clone() else {
            return;
        };
        pointer.pointer_motion(x, y);
    }

    pub fn send_key(&self, key: u32, pressed: bool) {
        let Some(keyboard) = self.client.borrow().keyboard.clone() else {
            return;
        };
        let now = self.now();
        keyboard.keyboard_key(key, pressed);
        keyboard.frame(now);
    }

    pub fn send_modifiers(
        &self,
        mods_depressed: u32,
        mods_latched: u32,
        mods_locked: u32,
        group: u32,
    ) {
        let Some(keyboard) = self.client.borrow().keyboard.clone() else {
            return;
        };
        let now = self.now();
        keyboard.keyboard_send_xkb_modifiers(mods_depressed, mods_latched, mods_locked, group);
        keyboard.frame(now);
    }

    pub fn send_button(&self, button: u32, pressed: bool) {
        let Some(pointer) = self.client.borrow().pointer.clone() else {
            return;
        };
        pointer.button_button(button, pressed);
    }

    pub fn send_scroll_discrete(&self, x: i32, y: i32) {
        let Some(pointer) = self.client.borrow().pointer.clone() else {
            return;
        };
        pointer.scroll_discrete(x, y);
    }

    pub fn send_scroll_delta(&self, x: f64, y: f64) {
        let Some(pointer) = self.client.borrow().pointer.clone() else {
            return;
        };
        pointer.scroll_delta(x, y);
    }

    pub fn send_scroll_stop(&self, x: bool, y: bool) {
        let Some(pointer) = self.client.borrow().pointer.clone() else {
            return;
        };
        pointer.scroll_stop(x, y);
    }

    pub fn send_pointer_frame(&self) {
        let Some(pointer) = self.client.borrow().pointer.clone() else {
            return;
        };
        let now = self.now();
        pointer.frame(now);
    }

    fn now(&self) -> u64 {
        self.eis_ctx.get().map_or(0, |ctx| ctx.now())
    }

    /// The current pointer and keyboard devices.
    fn devices(&self) -> (Option<libeis::Device>, Option<libeis::Device>) {
        let c = self.client.borrow();
        (c.pointer.clone(), c.keyboard.clone())
    }

    /// Whether a receiver client is connected (for tests and the input
    /// capture protocol's state).
    pub fn has_client(&self) -> bool {
        self.client.borrow().handle.is_some()
    }

    /// Whether the pointer and the keyboard devices exist (for tests).
    pub fn has_devices(&self) -> (bool, bool) {
        let c = self.client.borrow();
        (c.pointer.is_some(), c.keyboard.is_some())
    }
}
