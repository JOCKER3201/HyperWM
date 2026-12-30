// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The protocol's manager vector holds `Sp`s: generated constructors return `Sp` (docs/API.md, section 8); nothing else owns them. The tokens are `Up`s built with `make_unique_cyclic` because their handlers capture the object.
// - The protocol keeps the `Wp` its constructor gets (`self_`), which the manager-bind handlers capture.
// - `on_manager_resource_destroy` takes `Option<Resource>` (the resource is null inside the destroy callback).
// - `ActivationToken::client` is a `Client` handle (compared by identity; it can be dead). New tokens are registered with an empty `()` payload for 12 average months (12 * 2629746 s).

use std::rc::Rc;
use std::time::Duration;

use hyperwm_protocols::xdg_activation_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::state::view_state::view_state;
use crate::desktop::view::view::ViewType;
use crate::log;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::token_manager::G_TOKEN_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

const MAX_TOKENS_IN_CACHE: usize = 1024;
const MAX_TOKENS_PER_CLIENT: usize = 16;

/// Token lifetime: twelve average Gregorian months.
const TOKEN_LIFETIME: Duration = Duration::from_secs(12 * 2_629_746);

/// The activation token.
pub struct ActivationToken {
    token: String,
    can_activate: bool,
    /// READ-ONLY: can be dead
    client: Client,
}

impl Object for ActivationToken {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let token_manager = G_TOKEN_MANAGER.pin();
        token_manager.remove_token(token_manager.get_token(&self.token));
    }
}
hyperwm_utils::impl_castable!(ActivationToken);

impl ActivationToken {
    /// Creates a new instance.
    pub fn new(client: Client, can_activate: bool) -> ActivationToken {
        ActivationToken {
            token: G_TOKEN_MANAGER
                .pin()
                .register_new_token(Rc::new(()), TOKEN_LIFETIME),
            can_activate,
            client,
        }
    }

    /// Returns whether it activate.
    pub fn can_activate(&self) -> bool {
        self.can_activate
    }

    /// Returns the token.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Returns the client.
    pub fn client(&self) -> Client {
        self.client.clone()
    }
}

/// The xdg activation token.
pub struct XdgActivationToken {
    resource: Sp<xdg_activation_v1::XdgActivationTokenV1>,

    serial: Mut<u32>,
    app_id: Mut<String>,
    committed: Mut<bool>,
}

impl Object for XdgActivationToken {}
hyperwm_utils::impl_castable!(XdgActivationToken);

impl XdgActivationToken {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgActivationToken>,
        resource: Sp<xdg_activation_v1::XdgActivationTokenV1>,
    ) -> XdgActivationToken {
        let s = XdgActivationToken {
            resource,
            serial: Mut::new(0),
            app_id: Mut::new(String::new()),
            committed: Mut::new(false),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_ACTIVATION.pin().destroy_token(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_ACTIVATION.pin().destroy_token(&this);
            }
        });

        let t = this.clone();
        s.resource
            .set_set_serial(move |_r, serial, _seat| t.pin().serial.set(serial));

        let t = this.clone();
        s.resource
            .set_set_app_id(move |_r, appid| t.pin().app_id.set(appid.to_owned()));

        let t = this.clone();
        s.resource.set_commit(move |_r| {
            let this = t.pin();
            let rej = || {
                // is this fucking correct? Or should we just never send done???
                this.resource.send_done("");
            };

            // TODO: should we send a protocol error of already_used here
            // if it was used? the protocol spec doesn't say _when_ it should be sent...
            if this.committed.get() {
                log!(
                    Warn,
                    "possible protocol error, two commits from one token, rejecting"
                );
                rej();
                return;
            }

            this.committed.set(true);

            let can_activate = this.serial.get() != 0 && {
                let seat_manager = G_SEAT_MANAGER.pin();
                seat_manager.serial_valid(
                    seat_manager.seat_resource_for_client(&this.resource.client()),
                    this.serial.get(),
                    true,
                )
            };

            // send done with a new token
            let token = make_unique(ActivationToken::new(this.resource.client(), can_activate));
            let token_string = token.token().to_owned();
            PROTO_ACTIVATION.pin().sent_tokens.push(token);

            log!(Debug, "assigned new xdg-activation token {}", token_string);

            if !can_activate {
                log!(
                    Debug,
                    "new xdg activation token {} has no activation rights, will be urgent-only",
                    token_string
                );
            }

            this.resource.send_done(&token_string);
            PROTO_ACTIVATION.pin().cleanup_tokens();
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The xdg activation protocol: its global and bound objects.
pub struct XdgActivationProtocol {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<XdgActivationProtocol>,

    /// tokens sent to apps
    sent_tokens: Mut<Vec<Up<ActivationToken>>>,

    managers: Mut<Vec<Sp<xdg_activation_v1::XdgActivationV1>>>,
    tokens: Mut<Vec<Up<XdgActivationToken>>>,
}

impl Object for XdgActivationProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgActivationProtocol: dyn IWaylandProtocol);

impl XdgActivationProtocol {
    /// Creates the xdg activation protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgActivationProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgActivationProtocol {
        XdgActivationProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            sent_tokens: Mut::new(Vec::new()),
            managers: Mut::new(Vec::new()),
            tokens: Mut::new(Vec::new()),
        }
    }

    /// `activate` request of `xdg_activation_v1`.
    fn on_activate(&self, token: &str, surface: &Resource) {
        let Some(index) = self.sent_tokens.position(|t| t.token() == token) else {
            log!(Warn, "activate event for non-existent token {}??", token);
            return;
        };

        let can_activate = self.sent_tokens.borrow()[index].can_activate();

        // remove token. It's been now spent.
        let spent = self.sent_tokens.remove(index);
        drop(spent);

        let surf = WlSurfaceResource::from_resource(surface);
        let pwindow = view_state()
            .query()
            .type_(ViewType::Window)
            .surface(surf)
            .run_window();

        if pwindow.is_null() {
            log!(
                Warn,
                "activate event for non-window or gone surface with token {}, ignoring",
                token
            );
            return;
        }

        if can_activate {
            pwindow.activate(false);
        } else {
            pwindow.mark_urgent();
        }
    }

    /// Enforces the per-client and global token cache limits.
    fn cleanup_tokens(&self) {
        if self.sent_tokens.is_empty() {
            return;
        }

        // Called after each insertion, so only the newest token's client can exceed its limit.
        let client = self.sent_tokens.borrow().last().map(|t| t.client());
        let Some(client) = client else {
            return;
        };
        let mut count = self
            .sent_tokens
            .borrow()
            .iter()
            .filter(|token| token.client() == client)
            .count();

        self.sent_tokens.erase_if(|token| {
            if token.client() != client || count <= MAX_TOKENS_PER_CLIENT {
                return false;
            }

            count -= 1;
            true
        });

        let len = self.sent_tokens.len();
        if len > MAX_TOKENS_IN_CACHE {
            let removed: Vec<Up<ActivationToken>> = self
                .sent_tokens
                .borrow_mut()
                .drain(0..(len - MAX_TOKENS_IN_CACHE))
                .collect(); // leaf
            drop(removed);
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: Option<Resource>) {
        self.managers.erase_if(|other| other.resource() == res);
    }

    /// Destroys the token.
    fn destroy_token(&self, token: &XdgActivationToken) {
        self.tokens.erase_if(|other| other.points_to(token));
    }

    /// Handles get token.
    fn on_get_token(&self, p_mgr: &xdg_activation_v1::XdgActivationV1, id: u32) {
        let client = p_mgr.client();
        let up = make_unique_cyclic(|this| {
            XdgActivationToken::new(
                this,
                xdg_activation_v1::XdgActivationTokenV1::new(&client, p_mgr.version(), id),
            )
        });
        let resource = up.downgrade();
        self.tokens.push(up);

        if !resource.pin().good() {
            p_mgr.no_memory();
            self.tokens.pop();
        }
    }
}

impl IWaylandProtocol for XdgActivationProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = xdg_activation_v1::XdgActivationV1::new(client, ver, id);
        self.managers.push(resource.clone());
        let t = self.self_.clone();
        resource.set_on_destroy(move |p| t.pin().on_manager_resource_destroy(p.resource()));

        let t = self.self_.clone();
        resource.set_destroy(move |p_mgr| t.pin().on_manager_resource_destroy(p_mgr.resource()));
        let t = self.self_.clone();
        resource.set_get_activation_token(move |p_mgr, id| t.pin().on_get_token(p_mgr, id));
        let t = self.self_.clone();
        resource.set_activate(move |_p_mgr, token, surface| t.pin().on_activate(token, surface));
    }
}

global!(
    /// The process-wide `XdgActivationProtocol` instance.
    pub static PROTO_ACTIVATION: XdgActivationProtocol
);
