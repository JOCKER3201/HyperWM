// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The constructor registers listeners on itself, so it takes `this: &Wp<Self>` and is built with `make_shared_cyclic`; it is crate-private (the window manager creates surfaces).
// The WM hints and the size hints are `Option`s of hyperwm-x11's ICCCM structs.
// Without X-Resource or without a pid in its reply the constructor goes on and still rechecks the supported properties and listens for resource changes.
// `configure` sends the position as the protocol's signed coordinates.
// While the window manager is being destroyed (its destructor emits `destroy` on every surface, and windows that go can reconfigure the remaining ones) a surface's X requests are dropped.
// The Wayland resource stays unassigned: the xwayland_surface_v1 object may be destroyed while its association stays (xwayland-shell-v1.xml), so its destroy listener must not dissociate.

use std::collections::HashMap;

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Wp};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_x11::icccm::{SizeHints, WmHints, wm_state};
use hyperwm_x11::x11rb::protocol::res;
use hyperwm_x11::x11rb::protocol::xproto;

use crate::helpers::time::time::{millis_steady, steady_now};
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::xwayland_shell::XWaylandSurfaceResource;
use crate::xwayland::xwayland::{G_XWAYLAND, x_atom};

/// The events an X11 surface emits.
#[derive(Default)]
pub struct XWaylandSurfaceEvents {
    /// maximized, fs, minimized, etc.
    pub state_changed: SignalT<()>,
    /// title, appid
    pub metadata_changed: SignalT<()>,
    pub destroy: SignalT<()>,

    /// associated / dissociated
    pub resource_change: SignalT<()>,

    pub set_geometry: SignalT<()>,
    pub configure_request: SignalT<CBox>,

    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub commit: SignalT<()>,
    pub pong: SignalT<()>,

    pub activate: SignalT<()>,
}

/// The state an X11 client requested for its surface.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct XWaylandSurfaceState {
    pub title: String,
    pub appid: String,

    // volatile state: is reset after the state-changed signal fires
    pub requests_maximize: Option<bool>,
    pub requests_fullscreen: Option<bool>,
    pub requests_minimize: Option<bool>,
}

/// The listeners an X11 surface keeps.
#[derive(Default)]
struct XWaylandSurfaceListeners {
    destroy_resource: ListenerHandle,
    destroy_surface: ListenerHandle,
    commit_surface: ListenerHandle,
}

/// One X window.
pub struct XWaylandSurface {
    pub surface: Mut<Wp<WlSurfaceResource>>,
    pub resource: Mut<Wp<XWaylandSurfaceResource>>,

    pub events: XWaylandSurfaceEvents,

    pub state: Mut<XWaylandSurfaceState>,

    pub x_id: u32,
    pub wl_id: Mut<u64>,
    pub wl_serial: Mut<u64>,
    pub last_ping_seq: Mut<u32>,
    pub pid: Mut<i32>,
    pub geometry: Mut<CBox>,
    pub override_redirect: Mut<bool>,
    pub withdrawn: Mut<bool>,
    pub fullscreen: Mut<bool>,
    pub maximized: Mut<bool>,
    pub minimized: Mut<bool>,
    pub mapped: Mut<bool>,
    pub modal: Mut<bool>,

    pub parent: Mut<Wp<XWaylandSurface>>,
    pub self_: Mut<Wp<XWaylandSurface>>,
    pub children: Mut<Vec<Wp<XWaylandSurface>>>,

    pub hints: Mut<Option<WmHints>>,
    pub size_hints: Mut<Option<SizeHints>>,
    pub atoms: Mut<Vec<u32>>,
    pub protocols: Mut<Vec<u32>>,
    pub role: Mut<String>,
    pub transient: Mut<bool>,

    listeners: Mut<XWaylandSurfaceListeners>,

    supported_props: Mut<HashMap<u32, bool>>,
    pub(crate) wm_name: Mut<Option<String>>,
    pub(crate) net_wm_name: Mut<Option<String>>,
}

impl Object for XWaylandSurface {}
hyperwm_utils::impl_castable!(XWaylandSurface);

impl XWaylandSurface {
    /// Creates a new instance.
    pub(crate) fn new(
        this: &Wp<XWaylandSurface>,
        x_id: u32,
        geometry: CBox,
        or: bool,
    ) -> XWaylandSurface {
        let s = XWaylandSurface {
            surface: Mut::new(Wp::default()),
            resource: Mut::new(Wp::default()),
            events: XWaylandSurfaceEvents::default(),
            state: Mut::new(XWaylandSurfaceState::default()),
            x_id,
            wl_id: Mut::new(0),
            wl_serial: Mut::new(0),
            last_ping_seq: Mut::new(0),
            pid: Mut::new(0),
            geometry: Mut::new(geometry),
            override_redirect: Mut::new(or),
            withdrawn: Mut::new(false),
            fullscreen: Mut::new(false),
            maximized: Mut::new(false),
            minimized: Mut::new(false),
            mapped: Mut::new(false),
            modal: Mut::new(false),
            parent: Mut::new(Wp::default()),
            self_: Mut::new(Wp::default()),
            children: Mut::new(Vec::new()),
            hints: Mut::new(None),
            size_hints: Mut::new(None),
            atoms: Mut::new(Vec::new()),
            protocols: Mut::new(Vec::new()),
            role: Mut::new(String::new()),
            transient: Mut::new(false),
            listeners: Mut::new(XWaylandSurfaceListeners::default()),
            supported_props: Mut::new(HashMap::new()),
            wm_name: Mut::new(None),
            net_wm_name: Mut::new(None),
        };

        // the pid query, the event mask, then the pid reply
        s.query_pid_and_select_events();

        // FIXME: this is a race, we need to listen to props changed
        s.recheck_supported_props();

        let t = this.clone();
        s.events.resource_change.listen_static(move |_| {
            if let Some(this) = t.try_pin() {
                this.ensure_listeners();
            }
        });

        s
    }

    /// The constructor's X-Resource pid query and event mask.
    fn query_pid_and_select_events(&self) {
        let Some(wm) = xwm() else {
            return;
        };
        let conn = wm.conn();

        let xres = wm.xres.get().is_some();
        let client_id_cookie = if xres {
            let spec = res::ClientIdSpec {
                client: self.x_id,
                mask: res::ClientIdMask::LOCAL_CLIENT_PID,
            };
            conn.res_query_client_ids_cookie(&[spec])
        } else {
            None
        };

        let values = xproto::ChangeWindowAttributesAux::new()
            .event_mask(xproto::EventMask::FOCUS_CHANGE | xproto::EventMask::PROPERTY_CHANGE);
        conn.change_window_attributes(self.x_id, &values);

        if !xres {
            return;
        }

        let Some(reply) = conn.reply(client_id_cookie) else {
            return;
        };

        let ppid = reply.ids.iter().find(|id| {
            u32::from(id.spec.mask) & u32::from(res::ClientIdMask::LOCAL_CLIENT_PID) != 0
                && !id.value.is_empty()
        });
        if let Some(ppid) = ppid {
            self.pid.set(ppid.value[0] as i32);
        }
    }

    fn recheck_supported_props(&self) {
        self.supported_props.borrow_mut().clear();

        let Some(wm) = xwm() else {
            return;
        };
        let conn = wm.conn();
        let list_reply = conn.list_properties(self.x_id);
        let get_reply = conn.get_property(
            false,
            self.x_id,
            x_atom("WM_PROTOCOLS"),
            u32::from(xproto::AtomEnum::ATOM),
            0,
            32,
        );

        if let Some(atoms) = list_reply {
            let mut props = self.supported_props.borrow_mut();
            for atom in atoms {
                props.insert(atom, true);
            }
        }

        if let Some(reply) = get_reply {
            let protocols = hyperwm_x11::icccm::values32(&reply);
            let mut props = self.supported_props.borrow_mut();
            for protocol in protocols {
                props.insert(protocol, true);
            }
        }
    }

    /// Ensures the listeners.
    pub(crate) fn ensure_listeners(&self) {
        let connected = self.listeners.borrow().destroy_surface.valid();

        if connected && !self.surface.valid() {
            let old = {
                let mut l = self.listeners.borrow_mut();
                (
                    std::mem::take(&mut l.destroy_surface),
                    std::mem::take(&mut l.commit_surface),
                )
            };
            drop(old);
        } else if !connected && self.surface.valid() {
            let surface = self.surface.get().lock();
            let t = self.self_.get();
            let destroy = surface.events.destroy.listen(move |_| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                if this.mapped.get() {
                    this.unmap();
                }

                this.surface.reset();
                let (a, b) = {
                    let mut l = this.listeners.borrow_mut();
                    (
                        std::mem::take(&mut l.destroy_surface),
                        std::mem::take(&mut l.commit_surface),
                    )
                };
                drop((a, b));
                this.events.resource_change.emit(());
            });

            let t = self.self_.get();
            let commit = surface.events.commit.listen(move |_| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                let surface = this.surface.get().lock();
                let has_texture = surface.valid() && surface.current.borrow().texture.valid();
                if has_texture && !this.mapped.get() {
                    this.map();
                    return;
                }

                if !has_texture && this.mapped.get() {
                    this.unmap();
                    return;
                }

                this.events.commit.emit(());
            });

            let mut l = self.listeners.borrow_mut();
            l.destroy_surface = destroy;
            l.commit_surface = commit;
        }

        if let Some(resource) = self.resource.get().try_pin() {
            let t = self.self_.get();
            let listener = resource.events.destroy.listen(move |_| {
                let Some(this) = t.try_pin() else {
                    return;
                };
                this.unmap();
                this.surface.reset();
                this.events.resource_change.emit(());
            });
            self.listeners.borrow_mut().destroy_resource = listener;
        }
    }

    /// `map()`.
    pub(crate) fn map(&self) {
        if self.mapped.get() {
            return;
        }

        crate::assert_or_abort!(self.surface.valid());

        if let Some(wm) = xwm() {
            wm.mapped_surfaces.push(self.self_.get());
            wm.mapped_surfaces_stacking.push(self.self_.get());
        }

        self.mapped.set(true);
        self.surface.pin().map();

        log!(
            Debug,
            "XWayland surface {:x} mapping",
            self as *const Self as usize
        );

        self.events.map.emit(());

        if let Some(wm) = xwm() {
            wm.update_client_list();
        }
    }

    /// `unmap()`.
    pub(crate) fn unmap(&self) {
        if !self.mapped.get() {
            return;
        }

        crate::assert_or_abort!(self.surface.valid());

        if let Some(wm) = xwm() {
            let me = self.self_.get();
            wm.mapped_surfaces.erase_if(|s| *s == me);
            wm.mapped_surfaces_stacking.erase_if(|s| *s == me);
        }

        self.mapped.set(false);
        self.events.unmap.emit(());
        self.surface.pin().unmap();

        log!(
            Debug,
            "XWayland surface {:x} unmapping",
            self as *const Self as usize
        );

        if let Some(wm) = xwm() {
            wm.update_client_list();
        }
    }

    pub(crate) fn consider_map(&self) {
        if self.mapped.get() {
            return;
        }

        if !self.surface.valid() {
            log!(Debug, "XWayland surface: consider_map, nope, no surface");
            return;
        }

        if self.surface.pin().current.borrow().texture.valid() {
            log!(
                Debug,
                "XWayland surface: considerMap, sure, we have a buffer"
            );
            self.map();
            return;
        }

        log!(
            Debug,
            "XWayland surface: consider_map, nope, we don't have a buffer"
        );
    }

    /// Returns whether it wants focus.
    pub fn wants_focus(&self) -> bool {
        let atoms = self.atoms.get();
        if atoms.is_empty() {
            return true;
        }

        let search: [u32; 10] = [
            x_atom("_NET_WM_WINDOW_TYPE_COMBO"),
            x_atom("_NET_WM_WINDOW_TYPE_DND"),
            x_atom("_NET_WM_WINDOW_TYPE_DROPDOWN_MENU"),
            x_atom("_NET_WM_WINDOW_TYPE_MENU"),
            x_atom("_NET_WM_WINDOW_TYPE_NOTIFICATION"),
            x_atom("_NET_WM_WINDOW_TYPE_POPUP_MENU"),
            x_atom("_NET_WM_WINDOW_TYPE_SPLASH"),
            x_atom("_NET_WM_WINDOW_TYPE_DESKTOP"),
            x_atom("_NET_WM_WINDOW_TYPE_TOOLTIP"),
            x_atom("_NET_WM_WINDOW_TYPE_UTILITY"),
        ];

        for searched in search {
            for a in &atoms {
                if *a == searched {
                    return false;
                }
            }
        }

        true
    }

    /// `configure(box)`.
    pub fn configure(&self, box_: &CBox) {
        let old_size = self.geometry.get().size();

        self.geometry.set(*box_);

        if let Some(surface) = self.surface.get().try_pin() {
            surface.pending.borrow_mut().updated.xwayland = true;
        }

        let values = xproto::ConfigureWindowAux::new()
            .x(box_.x as i32)
            .y(box_.y as i32)
            .width(box_.w as u32)
            .height(box_.h as u32)
            .border_width(0);
        let Some(wm) = xwm() else {
            return;
        };
        wm.conn().configure_window(self.x_id, &values);

        if box_.w == old_size.x && box_.h == old_size.y {
            // ICCCM requires a synthetic event when window size is not changed
            let e = xproto::ConfigureNotifyEvent {
                response_type: xproto::CONFIGURE_NOTIFY_EVENT,
                sequence: 0,
                event: self.x_id,
                window: self.x_id,
                above_sibling: x11rb_none(),
                x: box_.x as i32 as i16,
                y: box_.y as i32 as i16,
                width: box_.w as u16,
                height: box_.h as u16,
                border_width: 0,
                override_redirect: self.override_redirect.get(),
            };
            wm.conn().send_event(
                false,
                self.x_id,
                xproto::EventMask::STRUCTURE_NOTIFY,
                (&e).into(),
            );
        }

        wm.update_client_list();

        wm.conn().flush();
    }

    /// `activate(activate)`.
    pub fn activate(&self, activate: bool) {
        if self.override_redirect.get() && !activate {
            return;
        }
        self.set_withdrawn(false);
        if let Some(wm) = xwm() {
            wm.activate_surface(self.self_.lock(), activate);
        }
    }

    /// Sets the fullscreen.
    pub fn set_fullscreen(&self, fs: bool) {
        self.fullscreen.set(fs);
        if let Some(wm) = xwm() {
            wm.send_state(self.self_.lock());
        }
    }

    /// Sets the minimized.
    pub fn set_minimized(&self, mz: bool) {
        self.minimized.set(mz);
        if let Some(wm) = xwm() {
            wm.send_state(self.self_.lock());
        }
    }

    pub fn restack_to_top(&self) {
        let values = xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE);

        let Some(wm) = xwm() else {
            return;
        };
        wm.conn().configure_window(self.x_id, &values);

        let me = self.self_.get();
        if let Some(i) = wm.mapped_surfaces_stacking.position(|s| *s == me) {
            wm.mapped_surfaces_stacking
                .with_mut(|stack| stack[i..].rotate_left(1));
        }

        wm.update_client_list();

        wm.conn().flush();
    }

    /// `close()`.
    pub fn close(&self) {
        // Recheck the supported props, check if we maybe have WM_DELETE_WINDOW.
        self.recheck_supported_props();

        let supports_delete = self
            .supported_props
            .borrow()
            .get(&x_atom("WM_DELETE_WINDOW"))
            .copied()
            .unwrap_or(false);
        if supports_delete {
            let msg = [x_atom("WM_DELETE_WINDOW"), x11rb_current_time(), 0, 0, 0];
            if let Some(wm) = xwm() {
                wm.send_wm_message(&self.self_.lock(), msg, xproto::EventMask::NO_EVENT);
            }
        } else {
            let Some(wm) = xwm() else {
                return;
            };
            wm.conn().kill_client(self.x_id);
            wm.conn().flush();
        }
    }

    /// Sets the withdrawn.
    pub(crate) fn set_withdrawn(&self, withdrawn: bool) {
        self.withdrawn.set(withdrawn);
        let mut props = [wm_state::NORMAL, x11rb_none()];

        if self.withdrawn.get() {
            props[0] = wm_state::WITHDRAWN;
        } else if self.minimized.get() {
            props[0] = wm_state::ICONIC;
        } else {
            props[0] = wm_state::NORMAL;
        }

        if let Some(wm) = xwm() {
            wm.conn()
                .change_property32(self.x_id, x_atom("WM_STATE"), x_atom("WM_STATE"), &props);
        }
    }

    /// `ping()`.
    pub fn ping(&self) {
        let supports_ping = self.protocols.borrow().contains(&x_atom("_NET_WM_PING"));

        if !supports_ping {
            log!(
                Trace,
                "XWaylandSurface: XID {} does not support ping, just sending an instant reply",
                self.x_id
            );
            self.events.pong.emit(());
            return;
        }

        let msg = [
            x_atom("_NET_WM_PING"),
            millis_steady(&steady_now()) as u32,
            self.x_id,
            0,
            0,
        ];

        self.last_ping_seq.set(msg[1]);

        if let Some(wm) = xwm() {
            wm.send_wm_message(&self.self_.lock(), msg, xproto::EventMask::PROPERTY_CHANGE);
        }
    }

    /// The geometry's position.
    pub fn position(&self) -> Vector2D {
        self.geometry.get().pos()
    }
}

/// The window manager, unless it is being destroyed.
fn xwm() -> Option<hyperwm_utils::memory::Pinned<crate::xwayland::xwm::Xwm>> {
    G_XWAYLAND.try_pin()?.wm.try_pin()
}

/// `XCB_NONE` / `XCB_WINDOW_NONE`.
pub(crate) const fn x11rb_none() -> u32 {
    0
}

pub(crate) const fn x11rb_current_time() -> u32 {
    0
}
